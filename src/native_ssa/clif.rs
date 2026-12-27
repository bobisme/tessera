//! x86-64 GNU/Linux SysV ELF emitter for the native CPU private object ABI.

mod checks;
mod lanes;
use super::rows::{LaneAccess, releases_buffer};
use super::{
    Body, Compare, Constant, Edge, FunctionId, Math, Op, Scalar, Signature, SiteId, SiteShift,
    Terminator, Type, ValueId, Verified,
};
use checks::{Before, Check};
use cranelift_codegen::{
    Context,
    control::ControlPlane,
    cursor::{Cursor, FuncCursor},
    ir::{
        AbiParam, Block, BlockArg, Function, InstBuilder, InstructionData, MemFlags, Opcode,
        StackSlotData, StackSlotKind, TrapCode, Value,
        condcodes::{FloatCC, IntCC},
        immediates::{Ieee32, Ieee64},
        types::{F32, F64, I8, I32, I64},
    },
    isa::{self, CallConv},
    settings::{self, Configurable},
};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
use cranelift_module::{
    DataDescription, FuncId, Linkage, Module, ModuleReloc, ModuleResult, default_libcall_names,
};
use cranelift_object::{ObjectBuilder, ObjectModule};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};

#[derive(Debug)]
pub(crate) enum Error {
    RuntimeSymbol {
        function: FunctionId,
        symbol: String,
    },
    SignatureTooLarge(FunctionId),
    Codegen(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RuntimeSymbol { function, symbol } => {
                write!(
                    f,
                    "{function}: no admitted versioned runtime symbol with matching signature for {symbol:?}"
                )
            }
            Self::SignatureTooLarge(function) => {
                write!(f, "{function}: private ABI word array is too large")
            }
            Self::Codegen(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for Error {}

/// Produce one relocatable object. The launcher is responsible for admission,
/// private staging, runtime symbol resolution, and expanding failure sites.
/// Each admitted symbol must implement the specified logical signature using
/// the private object convention. An infallible helper must return status 0.
pub(crate) fn emit(source: Verified<'_>, runtime: &[(&str, &Signature)]) -> Result<Vec<u8>, Error> {
    // Check the entire module before creating or defining any object symbols.
    let mut declarations = Vec::with_capacity(source.functions.len());
    for (index, function) in source.functions.iter().enumerate() {
        let id = FunctionId(index);
        let symbol = if function.body.is_some() {
            format!("tessera_fn_{index}")
        } else if versioned_symbol(&function.name)
            && !function.name.starts_with("tessera_fn_")
            && runtime
                .iter()
                .any(|&(name, signature)| name == function.name && signature == &function.signature)
        {
            super::rows::symbol(&function.name).to_owned()
        } else {
            return Err(Error::RuntimeSymbol {
                function: id,
                symbol: function.name.clone(),
            });
        };
        let size = |types| word_bytes(types).ok_or(Error::SignatureTooLarge(id));
        declarations.push((
            symbol,
            size(&function.signature.params)?,
            size(&function.signature.results)?,
        ));
    }

    let mut flags = settings::builder();
    flags.set("opt_level", "speed").map_err(codegen)?;
    flags.set("is_pic", "true").map_err(codegen)?;
    flags.set("enable_verifier", "true").map_err(codegen)?;
    // A frame larger than a page touches each page in order, so that a stack
    // that runs out always reaches its guard.
    flags.set("enable_probestack", "true").map_err(codegen)?;
    flags
        .set("probestack_strategy", "inline")
        .map_err(codegen)?;
    let target = "x86_64-unknown-linux-gnu"
        .parse()
        .expect("fixed target triple");
    let isa = isa::lookup(target)
        .map_err(codegen)?
        .finish(settings::Flags::new(flags))
        .map_err(codegen)?;
    let mut object = ObjectModule::new(
        ObjectBuilder::new(isa, "tessera_native", default_libcall_names()).map_err(codegen)?,
    );
    let mut signature = object.make_signature();
    signature.call_conv = CallConv::SystemV;
    signature.params.extend([AbiParam::new(I64); 3]);
    signature.returns.push(AbiParam::new(I32));

    let symbols = source
        .functions
        .iter()
        .zip(&declarations)
        .map(|(function, (symbol, ..))| {
            let linkage = if function.body.is_some() && CROSSINGS.lock().unwrap().is_none() {
                Linkage::Hidden
            } else {
                Linkage::Import
            };
            object
                .declare_function(symbol, linkage, &signature)
                .map_err(codegen)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let enter = if source.recursive.is_empty() {
        None
    } else {
        let mut signature = signature.clone();
        signature.params.insert(0, AbiParam::new(I64));
        let name = super::groups::ENTER;
        let id = object.declare_function(name, Linkage::Import, &signature);
        Some(id.map_err(codegen)?)
    };
    // The reference evaluates these with Rust's methods, which bind the C
    // library's functions. Import a symbol only when it is used so that other
    // objects keep their link dependencies.
    let mut libm = BTreeMap::new();
    for (symbol, (ty, arity)) in source.libm() {
        let float = AbiParam::new(if ty == Type::F32 { F32 } else { F64 });
        let mut signature = object.make_signature();
        signature.call_conv = CallConv::SystemV;
        signature.params.extend(vec![float; arity]);
        signature.returns.push(float);
        let function = object.declare_function(symbol, Linkage::Import, &signature);
        libm.insert(symbol, function.map_err(codegen)?);
    }
    let names: Vec<_> = declarations
        .iter()
        .map(|(name, ..)| name.as_str())
        .collect();
    let mut context = object.make_context();
    let mut builder_context = FunctionBuilderContext::new();
    let cross = object
        .declare_function(if has("real") { "nc_large_v1" } else { "nc_seq_i64_release_v1" }, Linkage::Import, &signature)
        .map_err(codegen)?;
    let mut wide = vec![None; source.functions.len()];
    let mut wide_signature = signature.clone();
    wide_signature.params.push(AbiParam::new(I64));
    let mut over = vec![false; source.functions.len()];
    let given = CROSSINGS.lock().unwrap().take();
    let only = given.is_some();
    let mut entries = given.unwrap_or_else(|| vec![vec![]; source.functions.len()]);
    if has("apart") {
        for (index, function) in source.functions.iter().enumerate() {
            over[index] = function.body.as_ref().is_some_and(|body| std::env::var("WIDE_SET").is_err() || !Trial::new(source, body, index).risky.is_empty());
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
            needs[index] |= Trial::new(source, body, index).large.is_none_or(|set| !set.is_empty());
        }
        for (index, _) in needs.iter().enumerate().filter(|(_, needs)| **needs) {
            let name = format!("tessera_wide_{index}");
            wide[index] = Some(object.declare_function(&name, Linkage::Hidden, &wide_signature).map_err(codegen)?);
        }
        eprintln!("apart: {} functions, {} can go over, {} need a general copy", source.functions.iter().filter(|f| f.body.is_some()).count(), over.iter().filter(|x| **x).count(), needs.iter().filter(|x| **x).count());
    }
    if has("copy") {
        for (index, function) in source.functions.iter().enumerate() {
            if function.body.is_some() {
                let name = format!("tessera_wide_{index}");
                wide[index] = Some(object.declare_function(&name, Linkage::Hidden, &signature).map_err(codegen)?);
            }
        }
    }
    let called: BTreeSet<usize> = source.functions.iter().filter_map(|function| function.body.as_ref()).flat_map(|body| &body.blocks).filter_map(|block| match &block.exit.as_ref().unwrap().term {
        Terminator::TryCall { callee, .. } => Some(callee.0),
        _ => None,
    }).collect();
    let active = object.declare_function("nc_large_on_v1", Linkage::Import, &signature).map_err(codegen)?;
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
    let twice = all.clone().map(|it| (it, false)).chain(all.filter(|_| has("copy") || has("apart")).map(|it| (it, true)));
    let started = std::time::Instant::now();
    let mut half = None;
    for ((index, function), second) in twice {
        let Some(body) = &function.body else { continue };
        if only && !second {
            continue;
        }
        if second && half.is_none() {
            half = Some(started.elapsed());
        }
        let apart = second && has("apart");
        if apart && wide[index].is_none() {
            continue;
        }
        context.func.signature = if apart { wide_signature.clone() } else { signature.clone() };
        let builder = FunctionBuilder::new(&mut context.func, &mut builder_context);
        let before = Before::new(body);
        let checks = checks::find(body, FunctionId(index), &names);
        let mut lowering = Lowering::new(body, builder);
        lowering.trial = Trial::new(source, body, index);
        lowering.trial.copy = second && !apart;
        lowering.trial.apart = apart;
        lowering.trial.general = apart;
        lowering.trial.over = over.clone();
        lowering.trial.wide = wide[index];
        lowering.trial.cross = Some(cross);
        lowering.trial.active = Some(active);
        // Cranelift would keep the test of an owner that is always empty.
        let instructions = body.blocks.iter().flat_map(|block| &block.instructions);
        let empty: BTreeSet<_> = instructions
            .filter(|instruction| matches!(instruction.op, Op::EmptyOwner(_)))
            .map(|instruction| instruction.results[0])
            .collect();
        let (mut args_bytes, mut results_bytes) = (0, 0);
        for block in &body.blocks {
            let mut reserve = |callee: FunctionId| {
                let (_, args, results) = declarations[callee.0];
                args_bytes = args_bytes.max(args);
                results_bytes = results_bytes.max(results);
            };
            for instruction in &block.instructions {
                if let Op::Call(callee, _) = instruction.op {
                    reserve(callee);
                }
            }
            if let Terminator::TryCall { callee, .. } = block.exit.as_ref().unwrap().term {
                reserve(callee);
            }
        }
        let args_bytes = args_bytes.max(if second { 24 } else { 0 });
        let results_bytes = results_bytes.max(if second { 16 } else { 0 });
        let call_args = lowering.scratch(args_bytes);
        let call_results = lowering.scratch(results_bytes);
        // DFS discovers each strict dominator before reaching any of its uses,
        // even when the source block IDs are not in dominance order.
        let mut pending = vec![0];
        // begin: every function starts in its general copy, to see how fast that is.
        if !second && has("begin") && let Some(wide) = wide[index] {
            pending.clear();
            let entry = lowering.blocks[0];
            let mut words = lowering.builder.block_params(entry).to_vec();
            words.push(lowering.builder.ins().iconst(I64, 0));
            let callee = object.declare_func_in_func(wide, lowering.builder.func);
            let call = lowering.builder.ins().call(callee, &words);
            let status = lowering.builder.inst_results(call)[0];
            let status = lowering.builder.ins().band_imm(status, 1);
            lowering.builder.ins().return_(&[status]);
        }
        if !second && !has("begin") && !called.contains(&index) && index != 0 && let Some(wide) = wide[index] {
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
            lowering.start(&mut object, cross, std::mem::take(&mut entries[index]))?;
        }
        let mut visited = vec![false; body.blocks.len()];
        loop {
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
            let block_index = block;
            let block = &body.blocks[block];
            for (at, instruction) in block.instructions.iter().enumerate() {
                lowering.own = checks[block_index].filter(|_| at + 1 == block.instructions.len());
                lowering.trial.last = match instruction.op {
                    Op::Checked(math, a, b) => Some((math, a, b, instruction.results[0])),
                    _ => None,
                };
                if apart && at > 0 {
                    lowering.keep(&block.instructions[at - 1].results);
                }
                if apart && let Some(&middle) = lowering.trial.middle.get(&(block_index, at)) {
                    lowering.builder.ins().jump(middle, &[]);
                    lowering.builder.switch_to_block(middle);
                    lowering.load_reads(block_index, at);
                }
                lowering.trial.now = at + 1 == block.instructions.len() && lowering.trial.limit_after(block);
                lowering.inside = match &instruction.op {
                    &Op::Load(buffer, index) | &Op::Store(buffer, index, _) => {
                        before.inside(block_index, buffer, index)
                    }
                    Op::Call(callee, args) if names[callee.0] == super::bytes::GET => {
                        before.inside(block_index, args[0], args[1])
                    }
                    _ => false,
                };
                if let Op::Call(callee, args) = &instruction.op {
                    let name = &declarations[callee.0].0;
                    if name == super::bytes::ENCODE {
                        lowering.encode(args[0], instruction.results[0]);
                        continue;
                    }
                    if name == super::bytes::GET {
                        lowering.byte(args, &instruction.results);
                        continue;
                    }
                    if let Some(access) = LaneAccess::of(name) {
                        lowering.lane(access, args, &instruction.results);
                        continue;
                    }
                    let release = releases_buffer(name);
                    if release && empty.contains(&args[0]) {
                        continue;
                    }
                    let after = release.then(|| lowering.unless_empty(args[0]));
                    lowering.call(
                        &mut object,
                        symbols[callee.0],
                        args,
                        &instruction.results,
                        call_args,
                        call_results,
                    );
                    if let Some(after) = after {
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
                } else if let Some((symbol, args)) = instruction
                    .results
                    .first()
                    .and_then(|result| instruction.op.libm(body.value_types[result.1]))
                {
                    lowering.libm(&mut object, libm[symbol], &args, &instruction.results);
                } else if let Op::Text(text) = &instruction.op {
                    lowering.constant(&mut object, text.as_bytes(), instruction.results[0])?;
                } else if let Op::Bytes(bytes) = &instruction.op {
                    lowering.constant(&mut object, bytes, instruction.results[0])?;
                } else if let Op::Checked(math, a, b) = instruction.op
                    && second
                    && !apart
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
                } else if let Op::Checked(math, a, b) = instruction.op
                    && (has("join") || lowering.trial.general)
                    && lowering.trial.now
                    && !lowering.trial.inner[block_index]
                    && math != Math::Div
                {
                    let can = |id: ValueId| lowering.trial.large.as_ref().is_none_or(|set| set.contains(&id.1));
                    let (first, second_word) = (can(a), can(b));
                    let risky = lowering.trial.large.is_none() || lowering.trial.risky.contains(&instruction.results[0].1);
                    lowering.own = None;
                    let words = [a, b].map(|id| lowering.value(id).scalar());
                    let (raw, failed) = checked(&mut lowering.builder, math, words[0], words[1]);
                    let failed = match small_limit() {
                        Some(limit) => {
                            let beyond = lowering.beyond(raw, limit);
                            lowering.builder.ins().bor(failed, beyond)
                        }
                        None => failed,
                    };
                    let mut failed = risky.then_some(failed);
                    if has("band") || lowering.trial.general {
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
                    let value = lowering.go_on(&mut object, cross, failed, raw, words, math as i64, I64);
                    lowering.values[instruction.results[0].1] = Some(Repr::Scalar(value));
                    lowering.values[instruction.results[1].1] = Some(lowering.known(false));
                } else if let Op::I64ToF64(a) = instruction.op && apart {
                    lowering.own = None;
                    let word = lowering.value(a).scalar();
                    let raw = lowering.builder.ins().fcvt_from_sint(F64, word);
                    let band = lowering.in_band(&[word]);
                    let value = lowering.go_on(&mut object, cross, band, raw, [word, word], 6, F64);
                    lowering.values[instruction.results[0].1] = Some(Repr::Scalar(value));
                } else if let Op::Checked(Math::Div, a, b) = instruction.op
                    && apart
                    && body.value_types[a.1] == Type::I64
                    && lowering.trial.large.as_ref().is_none_or(|set| set.contains(&a.1) || set.contains(&b.1))
                {
                    lowering.own = None;
                    let words = [a, b].map(|id| lowering.value(id).scalar());
                    let (raw, _) = checked(&mut lowering.builder, Math::Div, words[0], words[1]);
                    let zero = lowering.builder.ins().icmp_imm(IntCC::Equal, words[1], 0);
                    let band = lowering.in_band(&words);
                    let known = lowering.builder.ins().icmp_imm(IntCC::NotEqual, words[1], 0);
                    let band = lowering.builder.ins().band(band, known);
                    let value = lowering.go_on(&mut object, cross, band, raw, words, 3, I64);
                    lowering.values[instruction.results[0].1] = Some(Repr::Scalar(value));
                    lowering.values[instruction.results[1].1] = Some(Repr::Scalar(zero));
                } else if let Op::Compare(order, a, b) = instruction.op
                    && (has("compare") || lowering.trial.general)
                    && !matches!(order, Compare::Eq | Compare::Ne)
                    && body.value_types[a.1] == Type::I64
                    && !(lowering.trial.constant[a.1] && lowering.trial.constant[b.1])
                    && !lowering.trial.inner[block_index]
                    && lowering.trial.large.as_ref().is_none_or(|set| set.contains(&a.1) || set.contains(&b.1))
                {
                    lowering.own = None;
                    let words = [a, b].map(|id| lowering.value(id).scalar());
                    let look: Vec<_> = [(a, words[0]), (b, words[1])].into_iter().filter(|(id, _)| !lowering.trial.constant[id.1] && lowering.trial.large.as_ref().is_none_or(|set| set.contains(&id.1))).map(|(_, word)| word).collect();
                    let raw = compare(&mut lowering.builder, order, words[0], words[1]);
                    let band = lowering.in_band(&look);
                    let value = lowering.go_on(&mut object, cross, band, raw, words, 10 + order as i64, I8);
                    lowering.values[instruction.results[0].1] = Some(Repr::Scalar(value));
                } else {
                    lowering.instruction(&instruction.op, &instruction.results);
                }
            }
            if apart && let Some(last) = block.instructions.last() {
                lowering.keep(&last.results);
            }
            let end = block.instructions.len();
            if apart && let Some(&middle) = lowering.trial.middle.get(&(block_index, end)) {
                lowering.builder.ins().jump(middle, &[]);
                lowering.builder.switch_to_block(middle);
                lowering.load_reads(block_index, end);
            }
            let term = &block.exit.as_ref().expect("verified terminator").term;
            pending.extend(term.successors().rev().map(|target| target.1));
            if let Terminator::TryCall {
                callee,
                args,
                success,
                cleanup,
                sites,
            } = term
            {
                // A call from outside moves to the stack for recursion.
                let target = *callee;
                let enter = enter.filter(|_| {
                    source.is_recursive(*callee) && !source.is_recursive(FunctionId(index))
                });
                let callee = if apart { wide[callee.0].unwrap_or(symbols[callee.0]) } else { symbols[callee.0] };
                let status = match enter {
                    Some(enter) => {
                        lowering.enter(&mut object, enter, callee, args, [call_args, call_results])
                    }
                    None => lowering.invoke(&mut object, callee, args, call_args, call_results),
                };
                lowering.try_call(&mut object, target, status, call_results, *success, cleanup.as_ref(), *sites);
            } else {
                lowering.terminate_or_cross(&mut object, term);
            }
        }
        let mut saved = std::mem::take(&mut lowering.trial.entries);
        lowering.builder.seal_all_blocks();
        lowering.builder.finalize();
        let symbol = if second { wide[index].unwrap() } else { symbols[index] };
        if !second {
            entries[index] = std::mem::take(&mut saved);
        }
        define(&mut object, symbol, &mut context)
            .map_err(|error| codegen(format_args!("{}: {error}", FunctionId(index))))?;
        object.clear_context(&mut context);
    }
    if std::env::var_os("WIDE_TRIAL").is_some() {
        let all = started.elapsed();
        let first = half.unwrap_or(all);
        eprintln!("trial: code {} bytes, first copy {:.1} ms, second {:.1} ms", CODE.swap(0, std::sync::atomic::Ordering::Relaxed), first.as_secs_f64() * 1e3, (all - first).as_secs_f64() * 1e3);
    }
    object.finish().emit().map_err(codegen)
}
static CODE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Where LLVM's fast code crosses: for each function its entries, once it is written.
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
struct Trial {
    /// The general copy is a function of its own, and these are its entries: a block, whether it is entered behind a call that
    /// leads to it (else before its last instruction), and what the frame holds.
    apart: bool,
    raw: Option<Value>,
    entries: Vec<(usize, usize, Vec<ValueId>)>,
    over: Vec<bool>,
    wide: Option<FuncId>,
    frame: Option<(cranelift_codegen::ir::StackSlot, u32)>,
    /// The word of the home frame where each value lives that crosses blocks.
    homes: Vec<Option<i32>>,
    home: Option<cranelift_codegen::ir::StackSlot>,
    constants: Vec<Option<Constant>>,
    edges: std::collections::VecDeque<Option<Block>>,
    middle: BTreeMap<(usize, usize), Block>,
    active: Option<FuncId>,
    /// Whether a general block is lowered now.
    general: bool,
    /// The general copy of each block that something enters, and those that are not lowered yet.
    copies: BTreeMap<usize, Block>,
    todo: Vec<usize>,
    last: Option<(Math, ValueId, ValueId, ValueId)>,
    /// The values that can be large, and the results of checks that are not proven, if a file says so.
    large: Option<BTreeSet<usize>>,
    risky: BTreeSet<usize>,
    inner: Vec<bool>,
    band: bool,
    exit: bool,
    /// This is the second copy, in which arithmetic on Ints is a call.
    copy: bool,
    limit: Vec<bool>,
    live: Vec<Vec<ValueId>>,
    constant: Vec<bool>,
    cross: Option<FuncId>,
    /// The current instruction is a check for the limit of an Int.
    now: bool,
    length: Vec<bool>,
    slot: Option<cranelift_codegen::ir::StackSlot>,
}

fn small_limit() -> Option<i64> {
    std::env::var("WIDE_LIMIT").ok().map(|n| n.parse().unwrap())
}

fn has(name: &str) -> bool {
    std::env::var("WIDE_TRIAL").is_ok_and(|trials| trials.split(',').any(|trial| trial == name))
}

impl Trial {
    /// Whether the block ends in a check for the limit of an Int.
    fn limit_after(&self, block: &super::Block) -> bool {
        match &block.exit.as_ref().unwrap().term {
            Terminator::Branch(_, yes, _) => self.limit[yes.target.1],
            _ => false,
        }
    }

    fn new(source: Verified<'_>, body: &Body, index: usize) -> Self {
        let mut limit: Vec<bool> = body.blocks.iter().map(|block| {
            let term = &block.exit.as_ref().unwrap().term;
            term.failure().is_some_and(|(site, _)| {
                let message = source.failure_sites[site.0].message.as_deref();
                message.is_some_and(|text| text.contains("this Int needs more than 64 bits"))
            })
        }).collect();
        let mut fused = BTreeSet::new();
        for block in &body.blocks {
            if let Some(last) = block.instructions.last()
                && let Op::Checked(Math::Add | Math::Sub | Math::Mul, a, _) = last.op
                && body.value_types[a.1] == Type::I64
                && let Terminator::Branch(flag, yes, _) = &block.exit.as_ref().unwrap().term
                && *flag == last.results[1]
                && body.blocks[yes.target.1].exit.as_ref().unwrap().term.failure().is_none()
                && !matches!(body.blocks[yes.target.1].exit.as_ref().unwrap().term, Terminator::Unwind { .. })
            {
                limit[yes.target.1] = true;
                fused.insert(last.results[0].1);
            }
        }
        let mut constant = vec![false; body.value_types.len()];
        for instruction in body.blocks.iter().flat_map(|block| &block.instructions) {
            if matches!(instruction.op, Op::Const(_) | Op::Len(_)) {
                constant[instruction.results[0].1] = true;
            }
        }
        let mut length = vec![false; body.value_types.len()];
        for instruction in body.blocks.iter().flat_map(|block| &block.instructions) {
            if matches!(instruction.op, Op::Len(_)) {
                length[instruction.results[0].1] = true;
            }
        }
        let (mut large, mut risky) = (None, BTreeSet::new());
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
            risky.extend(&fused);
        }
        if large.is_none() {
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
        let inner = if has("loops") { innermost(body) } else { vec![false; body.blocks.len()] };
        let live = if has("exit") || has("two") || has("apart") { liveness(body) } else { vec![] };
        Self { band: has("band"), exit: has("exit"), copy: false, limit, live, constant, cross: None, now: false, length, slot: None, large, risky, inner, general: false, copies: BTreeMap::new(), todo: vec![], last: None, apart: false, raw: None, entries: vec![], over: vec![], wide: None, frame: None, homes: vec![], home: None, constants: vec![], edges: Default::default(), middle: BTreeMap::new(), active: None }
    }
}

/// The blocks of loops that contain no other loop.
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

/// `ObjectModule::define_function`, with one step between optimization and
/// register allocation.
fn define(object: &mut ObjectModule, id: FuncId, context: &mut Context) -> ModuleResult<()> {
    let plane = &mut ControlPlane::default();
    context.verify_if(object.isa())?;
    context.optimize(object.isa(), plane)?;
    recompute_stack_addresses(&mut context.func);
    context.verify_if(object.isa())?;
    let func = &context.func;
    let code = object
        .isa()
        .compile_function(func, &context.domtree, false, plane)?
        .apply_params(&func.params);
    let relocs: Vec<_> = code
        .buffer
        .relocs()
        .iter()
        .map(|reloc| ModuleReloc::from_mach_reloc(reloc, func, id))
        .collect();
    let alignment = u64::from(code.buffer.alignment);
    CODE.fetch_add(code.buffer.data().len(), std::sync::atomic::Ordering::Relaxed);
    object.define_function_bytes(id, alignment, code.buffer.data(), &relocs)
}

/// Compute the address of a call buffer where it is used. The optimizer keeps
/// one copy for the whole function, which is spilled and then loaded around
/// every call. In a frame over 4 KiB that load may follow a store to the slot
/// 4 KiB below, and the processor then waits for the store: 100 ns for each
/// row of `examples/csv-totals.tes` (bn-2f6o).
fn recompute_stack_addresses(func: &mut Function) {
    let mut cursor = FuncCursor::new(func);
    while cursor.next_block().is_some() {
        let mut near = BTreeMap::new();
        while let Some(inst) = cursor.next_inst() {
            for at in 0..cursor.func.dfg.inst_args(inst).len() {
                let address = cursor.func.dfg.inst_args(inst)[at];
                let Some(from) = cursor.func.dfg.value_def(address).inst() else {
                    continue;
                };
                let InstructionData::StackLoad {
                    opcode: Opcode::StackAddr,
                    stack_slot,
                    offset,
                } = cursor.func.dfg.insts[from]
                else {
                    continue;
                };
                let copy = *near
                    .entry(address)
                    .or_insert_with(|| cursor.ins().stack_addr(I64, stack_slot, offset));
                cursor.func.dfg.inst_args_mut(inst)[at] = copy;
            }
            // A register that holds it does not survive a call.
            if cursor.func.dfg.insts[inst].opcode().is_call() {
                near.clear();
            }
        }
    }
}

fn codegen(error: impl fmt::Display) -> Error {
    Error::Codegen(error.to_string())
}

fn versioned_symbol(name: &str) -> bool {
    let Some(stem) = name.strip_suffix("_v1") else {
        return false;
    };
    let mut bytes = stem.bytes();
    bytes
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn word_bytes(types: &[Type]) -> Option<u32> {
    let bytes = types.iter().try_fold(0i32, |bytes, ty| {
        bytes.checked_add(if matches!(ty, Type::Buffer(_)) { 16 } else { 8 })
    })?;
    Some(bytes as u32)
}

fn scalar_type(scalar: Scalar) -> cranelift_codegen::ir::Type {
    match scalar {
        Scalar::I64 => I64,
        Scalar::F32 => F32,
        Scalar::F64 => F64,
        Scalar::Bool => I8,
        Scalar::Utf8 | Scalar::Rows | Scalar::Byte => unreachable!("opaque storage"),
    }
}

#[derive(Clone, Copy)]
enum Repr {
    Scalar(Value),
    Buffer(Value, Value),
}

impl Repr {
    fn scalar(self) -> Value {
        let Self::Scalar(value) = self else {
            unreachable!("verified scalar")
        };
        value
    }

    fn buffer(self) -> (Value, Value) {
        let Self::Buffer(address, length) = self else {
            unreachable!("verified buffer")
        };
        (address, length)
    }

    fn parts(self) -> impl Iterator<Item = Value> {
        match self {
            Self::Scalar(value) => [Some(value), None],
            Self::Buffer(address, length) => [Some(address), Some(length)],
        }
        .into_iter()
        .flatten()
    }
}

struct Lowering<'a, 'b> {
    body: &'a Body,
    builder: FunctionBuilder<'b>,
    blocks: Vec<Block>,
    values: Vec<Option<Repr>>,
    results: Value,
    failure: Value,
    /// The check that the current instruction can take itself.
    own: Option<Check<'a>>,
    /// Whether the branches so far show that the current instruction reads or
    /// writes inside its buffer.
    inside: bool,
    /// The way out of the block if its check has taken the other one.
    passed: Option<&'a Edge>,
    trial: Trial,
}

impl<'a, 'b> Lowering<'a, 'b> {
    fn new(body: &'a Body, mut builder: FunctionBuilder<'b>) -> Self {
        let blocks: Vec<_> = body.blocks.iter().map(|_| builder.create_block()).collect();
        let entry = blocks[0];
        builder.append_block_params_for_function_params(entry);
        let [args, results, failure, ..] = *builder.block_params(entry) else {
            unreachable!("private ABI signature")
        };
        builder.switch_to_block(entry);
        let mut lowering = Self {
            body,
            builder,
            blocks,
            values: vec![None; body.value_types.len()],
            results,
            failure,
            own: None,
            inside: false,
            passed: None,
            trial: Trial { band: false, exit: false, copy: false, limit: vec![], live: vec![], constant: vec![], cross: None, now: false, length: vec![], slot: None, large: None, risky: BTreeSet::new(), inner: vec![], general: false, copies: BTreeMap::new(), todo: vec![], last: None, apart: false, raw: None, entries: vec![], over: vec![], wide: None, frame: None, homes: vec![], home: None, constants: vec![], edges: Default::default(), middle: BTreeMap::new(), active: None },
        };
        if lowering.builder.block_params(entry).len() == 3 {
            lowering.read_words(args, &body.blocks[0].params);
        }
        for (block, &native) in body.blocks.iter().zip(&lowering.blocks).skip(1) {
            for &param in &block.params {
                let representation = match body.value_types[param.1] {
                    Type::Scalar(ty) => {
                        Repr::Scalar(lowering.builder.append_block_param(native, scalar_type(ty)))
                    }
                    Type::Buffer(_) => {
                        let address = lowering.builder.append_block_param(native, I64);
                        let length = lowering.builder.append_block_param(native, I64);
                        Repr::Buffer(address, length)
                    }
                };
                lowering.values[param.1] = Some(representation);
            }
        }
        lowering
    }

    fn value(&self, value: ValueId) -> Repr {
        self.values[value.1].expect("verified dominating value")
    }

    fn read_words(&mut self, address: Value, ids: &[ValueId]) {
        let mut offset = 0;
        for &id in ids {
            self.values[id.1] = Some(self.read_value(address, &mut offset, id));
        }
    }

    fn read_value(&mut self, address: Value, offset: &mut i32, id: ValueId) -> Repr {
        let mut next_word = || {
            let word = self
                .builder
                .ins()
                .load(I64, MemFlags::new(), address, *offset);
            *offset += 8;
            word
        };
        let word = next_word();
        match self.body.value_types[id.1] {
            Type::Buffer(_) => Repr::Buffer(word, next_word()),
            Type::Scalar(ty) => Repr::Scalar(match ty {
                Scalar::I64 => word,
                Scalar::Bool => self.builder.ins().ireduce(I8, word),
                Scalar::Utf8 | Scalar::Rows | Scalar::Byte => unreachable!("opaque storage"),
                Scalar::F32 => {
                    let low = self.builder.ins().ireduce(I32, word);
                    self.builder.ins().bitcast(F32, MemFlags::new(), low)
                }
                Scalar::F64 => self.builder.ins().bitcast(F64, MemFlags::new(), word),
            }),
        }
    }

    fn write_words(&mut self, address: Value, ids: &[ValueId]) {
        let mut offset = 0;
        for &id in ids {
            for value in self.value(id).parts() {
                let word = match self.builder.func.dfg.value_type(value) {
                    I64 => value,
                    I8 => self.builder.ins().uextend(I64, value),
                    F32 => {
                        let low = self.builder.ins().bitcast(I32, MemFlags::new(), value);
                        self.builder.ins().uextend(I64, low)
                    }
                    F64 => self.builder.ins().bitcast(I64, MemFlags::new(), value),
                    _ => unreachable!("private ABI scalar"),
                };
                self.builder
                    .ins()
                    .store(MemFlags::new(), word, address, offset);
                offset += 8;
            }
        }
    }

    fn scratch(&mut self, bytes: u32) -> Value {
        if bytes == 0 {
            return self.builder.ins().iconst(I64, 0);
        }
        let slot = self.builder.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            bytes,
            3,
        ));
        self.builder.ins().stack_addr(I64, slot, 0)
    }

    fn call(
        &mut self,
        object: &mut ObjectModule,
        callee: FuncId,
        args: &[ValueId],
        results: &[ValueId],
        arg_slot: Value,
        result_slot: Value,
    ) {
        let status = self.invoke(object, callee, args, arg_slot, result_slot);
        // An admitted infallible helper must not return a nonzero status.
        self.builder
            .ins()
            .trapnz(status, TrapCode::user(1).unwrap());
        self.read_words(result_slot, results);
    }

    fn invoke(
        &mut self,
        object: &mut ObjectModule,
        callee: FuncId,
        args: &[ValueId],
        arg_slot: Value,
        result_slot: Value,
    ) -> Value {
        self.write_words(arg_slot, args);
        let callee = object.declare_func_in_func(callee, self.builder.func);
        let mut words = vec![arg_slot, result_slot, self.failure];
        let signature = self.builder.func.dfg.ext_funcs[callee].signature;
        if self.builder.func.dfg.signatures[signature].params.len() == 4 {
            words.push(self.builder.ins().iconst(I64, 0));
        }
        let call = self.builder.ins().call(callee, &words);
        self.builder.inst_results(call)[0]
    }

    /// Pass the address of a function to the runtime, which calls it.
    fn enter(
        &mut self,
        object: &mut ObjectModule,
        enter: FuncId,
        callee: FuncId,
        args: &[ValueId],
        [arg_slot, result_slot]: [Value; 2],
    ) -> Value {
        self.write_words(arg_slot, args);
        let callee = object.declare_func_in_func(callee, self.builder.func);
        let callee = self.builder.ins().func_addr(I64, callee);
        let enter = object.declare_func_in_func(enter, self.builder.func);
        let words = [callee, arg_slot, result_slot, self.failure];
        let call = self.builder.ins().call(enter, &words);
        self.builder.inst_results(call)[0]
    }

    fn libm(
        &mut self,
        object: &mut ObjectModule,
        callee: FuncId,
        args: &[ValueId],
        results: &[ValueId],
    ) {
        let callee = object.declare_func_in_func(callee, self.builder.func);
        let args: Vec<_> = args.iter().map(|&id| self.value(id).scalar()).collect();
        let call = self.builder.ins().call(callee, &args);
        let raw = self.builder.inst_results(call)[0];
        let failed = nonfinite(&mut self.builder, raw);
        let value = unless(&mut self.builder, failed, raw);
        self.values[results[0].1] = Some(Repr::Scalar(value));
        self.values[results[1].1] = Some(Repr::Scalar(failed));
    }

    /// Bind read-only bytes in this object as a handle.
    fn constant(
        &mut self,
        object: &mut ObjectModule,
        content: &[u8],
        result: ValueId,
    ) -> Result<(), Error> {
        let mut data = DataDescription::new();
        data.define(content.into());
        let id = object
            .declare_anonymous_data(false, false)
            .map_err(codegen)?;
        object.define_data(id, &data).map_err(codegen)?;
        let bytes = object.declare_data_in_func(id, self.builder.func);
        let address = self.builder.ins().symbol_value(I64, bytes);
        let length = self.builder.ins().iconst(I64, content.len() as i64);
        self.values[result.1] = Some(Repr::Buffer(address, length));
        Ok(())
    }

    fn try_call(
        &mut self,
        object: &mut ObjectModule,
        callee: FunctionId,
        status: Value,
        result_slot: Value,
        success: super::BlockId,
        cleanup: Option<&Edge>,
        sites: Option<SiteShift>,
    ) {
        let unpack = self.builder.create_block();
        let failure = self.builder.create_block();
        if self.trial.apart {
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
            self.go_over(object, success.1, 1, ids);
            for (id, value) in params.iter().zip(kept) {
                self.values[id.1] = value;
            }
            self.builder.switch_to_block(failed);
        }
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
        if let Some(sites) = sites.filter(|sites| sites.delta() != 0) {
            let flags = MemFlags::new();
            let site = self.builder.ins().load(I64, flags, self.failure, 0);
            let from = sites.from.0 as i64;
            let own = self
                .builder
                .ins()
                .icmp_imm(IntCC::UnsignedGreaterThanOrEqual, site, from);
            let named = self.builder.ins().iadd_imm(site, sites.delta());
            let site = self.builder.ins().select(own, named, site);
            self.builder.ins().store(flags, site, self.failure, 0);
        }
        if let Some(cleanup) = cleanup {
            let args = self.edge_args(cleanup);
            let dest = self.dest(cleanup.target.1);
            self.builder.ins().jump(dest, &args);
        } else {
            self.builder.ins().return_(&[status]);
        }

        // Only success has initialized staging. Pass the decoded values
        // along the edge, leaving the destination's SSA block params intact.
        self.builder.switch_to_block(unpack);
        let mut offset = 0;
        let params = self.body.blocks[success.1].params.clone();
        let mut args: Vec<BlockArg> = params
            .iter()
            .flat_map(|&id| self.read_value(result_slot, &mut offset, id).parts())
            .map(Into::into)
            .collect();
        if self.trial.apart {
            let mut offset = 0;
            args.clear();
            let values: Vec<_> = params.iter().map(|&id| self.read_value(result_slot, &mut offset, id)).collect();
            self.keep_as(&params, &values);
            self.trial.edges.push_back(None);
        } else if self.trial.general {
            args.extend(self.live_args(success.1));
        }
        let dest = self.dest(success.1);
        self.builder.ins().jump(dest, &args);
    }

    fn instruction(&mut self, op: &Op, results: &[ValueId]) {
        let get = |id: usize| self.values[id].expect("verified dominating value");
        let scalar = |id: ValueId| get(id.1).scalar();
        let mut flag = None;
        let value = match *op {
            Op::EmptyText | Op::EmptySpan | Op::EmptyRows | Op::EmptyBytes | Op::EmptyOwner(_) => {
                let zero = self.builder.ins().iconst(I64, 0);
                self.values[results[0].1] = Some(Repr::Buffer(zero, zero));
                return;
            }
            Op::Const(value) => constant(&mut self.builder, value),
            Op::Padding(scalar) => constant(&mut self.builder, Constant::zero(scalar)),
            Op::Checked(op, lhs, rhs) => {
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
                if let Some(limit) = small_limit()
                    && has("apart") && self.trial.now && op != Math::Div
                    && self.builder.func.dfg.value_type(raw) == I64
                {
                    let beyond = self.beyond(raw, limit);
                    failed = self.builder.ins().bor(failed, beyond);
                }
                flag = Some(failed);
                self.trial.raw = Some(raw);
                if self.own.take().is_some() {
                    raw
                } else {
                    unless(&mut self.builder, failed, raw)
                }
            }
            Op::CheckedSqrt(value) => {
                let raw = self.builder.ins().sqrt(scalar(value));
                let failed = nonfinite(&mut self.builder, raw);
                let value = unless(&mut self.builder, failed, raw);
                flag = Some(failed);
                value
            }
            Op::SignBit(value) => {
                let value = scalar(value);
                let bits = if self.builder.func.dfg.value_type(value) == F32 {
                    I32
                } else {
                    I64
                };
                let bits = self.builder.ins().bitcast(bits, MemFlags::new(), value);
                self.builder.ins().icmp_imm(IntCC::SignedLessThan, bits, 0)
            }
            Op::CheckedFloatToI64(value) => {
                let (value, failed) = float_to_i64(&mut self.builder, scalar(value));
                flag = Some(failed);
                value
            }
            Op::I64ToF64(value) => self.builder.ins().fcvt_from_sint(F64, scalar(value)),
            Op::I64ToF32(value) => self.builder.ins().fcvt_from_sint(F32, scalar(value)),
            Op::F32ToF64(value) => self.builder.ins().fpromote(F64, scalar(value)),
            Op::CheckedF64ToF32(value) => {
                let raw = self.builder.ins().fdemote(F32, scalar(value));
                let failed = nonfinite(&mut self.builder, raw);
                flag = Some(failed);
                unless(&mut self.builder, failed, raw)
            }
            Op::WrapAdd(lhs, rhs) => self.builder.ins().iadd(scalar(lhs), scalar(rhs)),
            Op::WrapSub(lhs, rhs) => self.builder.ins().isub(scalar(lhs), scalar(rhs)),
            Op::WrapMul(lhs, rhs) => self.builder.ins().imul(scalar(lhs), scalar(rhs)),
            Op::BitAnd(lhs, rhs) => self.builder.ins().band(scalar(lhs), scalar(rhs)),
            Op::Compare(cmp, lhs, rhs) => compare(&mut self.builder, cmp, scalar(lhs), scalar(rhs)),
            Op::Select(cond, yes, no) => {
                let (cond, yes, no) = (scalar(cond), get(yes.1), get(no.1));
                self.values[results[0].1] = Some(match (yes, no) {
                    (Repr::Buffer(yes_addr, yes_len), Repr::Buffer(no_addr, no_len)) => {
                        Repr::Buffer(
                            self.builder.ins().select(cond, yes_addr, no_addr),
                            self.builder.ins().select(cond, yes_len, no_len),
                        )
                    }
                    (yes, no) => {
                        Repr::Scalar(self.builder.ins().select(cond, yes.scalar(), no.scalar()))
                    }
                });
                return;
            }
            Op::Len(buffer) => get(buffer.1).buffer().1,
            Op::Load(buffer, index) => {
                let Type::Buffer(element) = self.body.value_types[buffer.1] else {
                    unreachable!("verified buffer")
                };
                let ty = scalar_type(element);
                let (buffer, index) = (get(buffer.1).buffer(), scalar(index));
                let (address, done) =
                    self.element(buffer, index, ty.bytes(), (results[1], true), Some(ty));
                let value = self.builder.ins().load(ty, MemFlags::new(), address, 0);
                self.checked(done, vec![value])[0]
            }
            Op::Store(buffer, index, value) => {
                let buffer = get(buffer.1).buffer();
                let (index, value) = (scalar(index), scalar(value));
                let width = self.builder.func.dfg.value_type(value).bytes();
                let (address, done) = self.element(buffer, index, width, (results[0], true), None);
                self.builder.ins().store(MemFlags::new(), value, address, 0);
                self.checked(done, vec![]);
                return;
            }
            Op::Call(..)
            | Op::CheckedExp(_)
            | Op::CheckedHypot(..)
            | Op::Text(_)
            | Op::Bytes(_) => {
                unreachable!("calls need object declarations")
            }
        };
        self.values[results[0].1] = Some(Repr::Scalar(value));
        if let Some(flag) = flag {
            self.values[results[1].1] = Some(Repr::Scalar(flag));
        }
    }

    /// One byte of a value as a word, or zero, and whether it exists.
    fn byte(&mut self, args: &[ValueId], results: &[ValueId]) {
        let buffer = self.value(args[0]).buffer();
        let index = self.value(args[1]).scalar();
        let (address, done) = self.element(buffer, index, 1, (results[1], false), Some(I64));
        let byte = self.builder.ins().uload8(I64, MemFlags::new(), address, 0);
        let byte = self.checked(done, vec![byte])[0];
        self.values[results[0].1] = Some(Repr::Scalar(byte));
    }

    /// Check an index and compute the address of its element. See
    /// [`Self::check`] for the block that this returns.
    fn element(
        &mut self,
        (address, length): (Value, Value),
        index: Value,
        width: u32,
        (id, polarity): (ValueId, bool),
        loaded: Option<cranelift_codegen::ir::Type>,
    ) -> (Value, Option<Block>) {
        // With an admitted count <= i64::MAX, unsigned comparison rejects
        // negative indices as well. No address is computed on the bad edge.
        let code = if polarity {
            IntCC::UnsignedGreaterThanOrEqual
        } else {
            IntCC::UnsignedLessThan
        };
        let flag = self.builder.ins().icmp(code, index, length);
        let done = self.check(flag, polarity, id, loaded.as_slice());
        let offset = self.builder.ins().imul_imm(index, i64::from(width));
        (self.builder.ins().iadd(address, offset), done)
    }

    fn edge_args(&mut self, edge: &Edge) -> Vec<BlockArg> {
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
        let mut args: Vec<BlockArg> = edge.args.iter().flat_map(|&id| self.value(id).parts()).map(Into::into).collect();
        if self.trial.general && !self.trial.apart {
            args.extend(self.live_args(edge.target.1));
        }
        args
    }

    fn live_args(&self, block: usize) -> Vec<BlockArg> {
        self.trial.live[block].iter().flat_map(|&id| self.value(id).parts()).map(Into::into).collect()
    }

    /// The block that an edge leads to, in the code that is lowered now.
    fn dest(&mut self, block: usize) -> Block {
        if self.trial.apart && let Some(own) = self.trial.edges.pop_front().expect("an edge") {
            return own;
        }
        if self.trial.general { self.copy_of(block) } else { self.blocks[block] }
    }

    fn copy_of(&mut self, block: usize) -> Block {
        if let Some(&copy) = self.trial.copies.get(&block) {
            return copy;
        }
        let copy = self.builder.create_block();
        if !self.trial.apart {
            self.builder.set_cold_block(copy);
        }
        let live = &self.trial.live[block][..];
        let ids: Vec<_> = self.body.blocks[block].params.iter().chain(live).copied().filter(|_| !self.trial.apart).collect();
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
        let live = &self.trial.live[block][..];
        let ids: Vec<_> = self.body.blocks[block].params.iter().chain(live).copied().filter(|_| !self.trial.apart).collect();
        for id in ids {
            let first = words.next().unwrap();
            self.values[id.1] = Some(match self.body.value_types[id.1] {
                Type::Scalar(_) => Repr::Scalar(first),
                Type::Buffer(_) => Repr::Buffer(first, words.next().unwrap()),
            });
        }
        self.passed = None;
        if self.trial.apart {
            self.load_reads(block, 0);
        }
    }

    /// Store the values in the frame and go on in the general copy.
    fn go_over(&mut self, object: &mut ObjectModule, block: usize, behind: usize, ids: Vec<ValueId>) {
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

    /// The values that instructions from `at` on, and all that follows, read.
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
        let callee = object.declare_func_in_func(self.trial.active.unwrap(), self.builder.func);
        let none = self.builder.ins().iconst(I64, 0);
        let call = self.builder.ins().call(callee, &[none, none, none]);
        self.builder.inst_results(call)[0]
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
    fn start(&mut self, object: &mut ObjectModule, cross: FuncId, entries: Vec<(usize, usize, Vec<ValueId>)>) -> Result<(), Error> {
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
        for (block, behind, ids) in &entries {
            firsts.push(table.len() as u32);
            let block = &body.blocks[*block];
            for id in ids {
                let raw = *behind == 2 && *id == block.instructions.last().unwrap().results[0];
                let given = *behind == 1 && block.params.contains(id);
                let Some(home) = self.trial.homes[id.1] else {
                    // A constant is in the frame, but nothing reads it there.
                    table.push(u16::MAX);
                    continue;
                };
                let own = body.value_types[id.1] == Type::I64 && !raw && !given && !has("noframe");
                assert!(home < 1 << 15);
                table.push(home as u16 | if own { 1 << 15 } else { 0 });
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
        let own = self.builder.ins().band_imm(to, 1 << 15);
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
        self.builder.switch_to_block(skip);
        let next = self.builder.ins().iadd_imm(at, 1);
        self.builder.ins().jump(turn, &[next.into()]);
        self.builder.switch_to_block(go);
        let mut switch = cranelift_frontend::Switch::new();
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
            if *behind >= 3 {
                let middle = self.builder.create_block();
                dest = *self.trial.middle.entry((*block, *behind - 3)).or_insert(middle);
            }
            if *behind == 0 {
                let middle = self.builder.create_block();
                dest = *self.trial.middle.entry((*block, self.body.blocks[*block].instructions.len() - 1)).or_insert(middle);
            }
            switch.set_entry(at as u128 + 1, dest);
        }
        let never = self.builder.create_block();
        switch.emit(&mut self.builder, entry, never);
        self.builder.switch_to_block(never);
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
            self.load_id(id);
        }
    }

    fn load_id(&mut self, id: ValueId) {
        {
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

    fn beyond(&mut self, raw: Value, limit: i64) -> Value {
        let moved = self.builder.ins().iadd_imm(raw, limit);
        self.builder.ins().icmp_imm(IntCC::UnsignedGreaterThan, moved, 2 * limit)
    }

    /// Whether one of the words stands for a large Int.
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
        let word = self.slow(object, cross, words, what, ty);
        self.builder.ins().jump(done, &[word.into()]);
        self.builder.switch_to_block(done);
        result
    }

    /// Compute out of the way what does not fit.
    fn slow(&mut self, object: &mut ObjectModule, cross: FuncId, words: [Value; 2], what: i64, ty: cranelift_codegen::ir::Type) -> Value {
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
        // soft: what a call would cost that changes no register.
        if has("soft") {
            self.builder.ins().stack_store(args, slot, 24);
        } else {
            self.builder.ins().call(callee, &[args, results, failure]);
        }
        self.builder.ins().stack_load(ty, slot, 24)
    }

    fn terminate_or_cross(&mut self, object: &mut ObjectModule, term: &Terminator) {
        let Terminator::Branch(cond, yes, no) = term else {
            return self.terminate(term);
        };
        if has("apart") && !self.trial.apart && self.trial.limit[yes.target.1] && self.passed.is_none()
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
            if math == Math::Mul || has("keepops") || small_limit().is_some() {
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
            return;
        }
        if has("two") && !self.trial.general && self.trial.limit[yes.target.1] && self.passed.is_none()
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
        if let Some(edge) = self.passed.take() {
            let args = self.edge_args(edge);
            let dest = self.dest(edge.target.1);
            self.builder.ins().jump(dest, &args);
            return;
        }
        match term {
            Terminator::TryCall { .. } => unreachable!("checked calls need object declarations"),
            Terminator::Jump(edge) => {
                let args = self.edge_args(edge);
                let dest = self.dest(edge.target.1);
                self.builder.ins().jump(dest, &args);
            }
            Terminator::Branch(cond, yes, no) => {
                // Each edge knows the condition.
                let id = *cond;
                let cond = self.value(id).scalar();
                let [yes_args, no_args] = [(yes, true), (no, false)].map(|(edge, taken)| {
                    if edge.args.contains(&id) || self.trial.general && !self.trial.apart {
                        self.values[id.1] = Some(self.known(taken));
                    }
                    self.edge_args(edge)
                });
                self.values[id.1] = Some(Repr::Scalar(cond));
                let (yes, no) = (self.dest(yes.target.1), self.dest(no.target.1));
                self.builder.ins().brif(cond, yes, &yes_args, no, &no_args);
            }
            Terminator::Return(values) => {
                self.write_words(self.results, values);
                let status = self.builder.ins().iconst(I32, if self.trial.general { 2 } else { 0 });
                self.builder.ins().return_(&[status]);
            }
            Terminator::Fail { .. } | Terminator::FailLanes { .. } => {
                let (site, lanes) = term.failure().expect("a failure");
                self.record(site, lanes);
                self.fail();
            }
            Terminator::Unwind {
                site,
                lanes,
                cleanup,
            } => {
                self.record(*site, lanes);
                let args = self.edge_args(cleanup);
                let dest = self.dest(cleanup.target.1);
                self.builder.ins().jump(dest, &args);
            }
            Terminator::Resume => self.fail(),
        }
    }

    /// Write `[site, lane count, lanes...]`; an absent lane is a zero word.
    fn record(&mut self, site: SiteId, lanes: &[ValueId]) {
        let mut words = vec![
            self.builder.ins().iconst(I64, site.0 as i64),
            self.builder.ins().iconst(I64, lanes.len() as i64),
        ];
        words.extend(lanes.iter().map(|&lane| self.value(lane).scalar()));
        if lanes.is_empty() {
            words.push(self.builder.ins().iconst(I64, 0));
        }
        assert!(
            words.len() <= super::FAILURE_WORDS,
            "verified failure lanes"
        );
        for (index, value) in words.into_iter().enumerate() {
            self.builder
                .ins()
                .store(MemFlags::new(), value, self.failure, 8 * index as i32);
        }
    }

    fn fail(&mut self) {
        let status = self.builder.ins().iconst(I32, 1);
        self.builder.ins().return_(&[status]);
    }
}

fn constant(builder: &mut FunctionBuilder<'_>, constant: Constant) -> Value {
    match constant {
        Constant::I64(value) => builder.ins().iconst(I64, value),
        Constant::F32(bits) => builder.ins().f32const(Ieee32::with_bits(bits)),
        Constant::F64(bits) => builder.ins().f64const(Ieee64::with_bits(bits)),
        Constant::Bool(value) => builder.ins().iconst(I8, i64::from(value)),
    }
}

fn zero(builder: &mut FunctionBuilder<'_>, ty: cranelift_codegen::ir::Type) -> Value {
    match ty {
        F32 => builder.ins().f32const(Ieee32::with_bits(0)),
        F64 => builder.ins().f64const(Ieee64::with_bits(0)),
        _ => builder.ins().iconst(ty, 0),
    }
}

/// Range check, then require an exact round trip. This needs no rounding
/// instruction or libcall on the baseline target: the integer part of an
/// in-range value is itself representable at the value's own width.
fn float_to_i64(builder: &mut FunctionBuilder<'_>, x: Value) -> (Value, Value) {
    let ty = builder.func.dfg.value_type(x);
    let [low, high] = [i64::MIN as f64, -(i64::MIN as f64)].map(|bound| {
        if ty == F32 {
            let bits = (bound as f32).to_bits();
            builder.ins().f32const(Ieee32::with_bits(bits))
        } else {
            builder.ins().f64const(Ieee64::with_bits(bound.to_bits()))
        }
    });
    let above = builder.ins().fcmp(FloatCC::GreaterThanOrEqual, x, low);
    let below = builder.ins().fcmp(FloatCC::LessThan, x, high);
    let value = builder.ins().fcvt_to_sint_sat(I64, x);
    let back = builder.ins().fcvt_from_sint(ty, value);
    let integral = builder.ins().fcmp(FloatCC::Equal, back, x);
    let in_range = builder.ins().band(above, below);
    let exact = builder.ins().band(in_range, integral);
    let failed = builder.ins().icmp_imm(IntCC::Equal, exact, 0);
    let placeholder = builder.ins().iconst(I64, 0);
    (builder.ins().select(failed, placeholder, value), failed)
}

/// The result, which has no meaning if the flag is set.
fn checked(builder: &mut FunctionBuilder<'_>, op: Math, lhs: Value, rhs: Value) -> (Value, Value) {
    let ty = builder.func.dfg.value_type(lhs);
    if ty == I64 {
        match op {
            Math::Add => builder.ins().sadd_overflow(lhs, rhs),
            Math::Sub => builder.ins().ssub_overflow(lhs, rhs),
            Math::Mul => builder.ins().smul_overflow(lhs, rhs),
            Math::Div => {
                let zero = builder.ins().icmp_imm(IntCC::Equal, rhs, 0);
                let min = builder.ins().icmp_imm(IntCC::Equal, lhs, i64::MIN);
                let minus_one = builder.ins().icmp_imm(IntCC::Equal, rhs, -1);
                let overflow = builder.ins().band(min, minus_one);
                let failed = builder.ins().bor(zero, overflow);
                let one = builder.ins().iconst(I64, 1);
                let safe_rhs = builder.ins().select(failed, one, rhs);
                (builder.ins().sdiv(lhs, safe_rhs), failed)
            }
        }
    } else {
        let value = match op {
            Math::Add => builder.ins().fadd(lhs, rhs),
            Math::Sub => builder.ins().fsub(lhs, rhs),
            Math::Mul => builder.ins().fmul(lhs, rhs),
            Math::Div => builder.ins().fdiv(lhs, rhs),
        };
        (value, nonfinite(builder, value))
    }
}

/// Zero in place of the result of an operation that failed.
fn unless(builder: &mut FunctionBuilder<'_>, failed: Value, value: Value) -> Value {
    let ty = builder.func.dfg.value_type(value);
    let placeholder = zero(builder, ty);
    builder.ins().select(failed, placeholder, value)
}

/// Flag infinities and NaNs, whose exponents are all ones.
fn nonfinite(builder: &mut FunctionBuilder<'_>, value: Value) -> Value {
    let ty = builder.func.dfg.value_type(value);
    let (bits_ty, exp_mask) = if ty == F32 {
        (I32, 0x7f80_0000)
    } else {
        (I64, 0x7ff0_0000_0000_0000)
    };
    let bits = builder.ins().bitcast(bits_ty, MemFlags::new(), value);
    let exponent = builder.ins().band_imm(bits, exp_mask);
    builder.ins().icmp_imm(IntCC::Equal, exponent, exp_mask)
}

fn compare(builder: &mut FunctionBuilder<'_>, cmp: Compare, lhs: Value, rhs: Value) -> Value {
    if builder.func.dfg.value_type(lhs).is_float() {
        let condition = match cmp {
            Compare::Eq => FloatCC::Equal,
            Compare::Ne => FloatCC::NotEqual,
            Compare::Lt => FloatCC::LessThan,
            Compare::Le => FloatCC::LessThanOrEqual,
            Compare::Gt => FloatCC::GreaterThan,
            Compare::Ge => FloatCC::GreaterThanOrEqual,
        };
        builder.ins().fcmp(condition, lhs, rhs)
    } else {
        let condition = match cmp {
            Compare::Eq => IntCC::Equal,
            Compare::Ne => IntCC::NotEqual,
            Compare::Lt => IntCC::SignedLessThan,
            Compare::Le => IntCC::SignedLessThanOrEqual,
            Compare::Gt => IntCC::SignedGreaterThan,
            Compare::Ge => IntCC::SignedGreaterThanOrEqual,
        };
        builder.ins().icmp(condition, lhs, rhs)
    }
}

#[cfg(all(
    test,
    target_arch = "x86_64",
    target_os = "linux",
    target_env = "gnu",
    target_pointer_width = "64"
))]
pub(super) mod tests;
