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
            let linkage = if function.body.is_some() {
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
    for (index, function) in source.functions.iter().enumerate() {
        let Some(body) = &function.body else { continue };
        context.func.signature = signature.clone();
        let builder = FunctionBuilder::new(&mut context.func, &mut builder_context);
        let before = Before::new(body);
        let checks = checks::find(body, FunctionId(index), &names);
        let mut lowering = Lowering::new(body, builder);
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
        let call_args = lowering.scratch(args_bytes);
        let call_results = lowering.scratch(results_bytes);
        // DFS discovers each strict dominator before reaching any of its uses,
        // even when the source block IDs are not in dominance order.
        let mut pending = vec![0];
        let mut visited = vec![false; body.blocks.len()];
        while let Some(block) = pending.pop() {
            if std::mem::replace(&mut visited[block], true) {
                continue;
            }
            if block != 0 {
                lowering.builder.switch_to_block(lowering.blocks[block]);
            }
            let block_index = block;
            let block = &body.blocks[block];
            for (at, instruction) in block.instructions.iter().enumerate() {
                lowering.own = checks[block_index].filter(|_| at + 1 == block.instructions.len());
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
                } else {
                    lowering.instruction(&instruction.op, &instruction.results);
                }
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
                let enter = enter.filter(|_| {
                    source.is_recursive(*callee) && !source.is_recursive(FunctionId(index))
                });
                let callee = symbols[callee.0];
                let status = match enter {
                    Some(enter) => {
                        lowering.enter(&mut object, enter, callee, args, [call_args, call_results])
                    }
                    None => lowering.invoke(&mut object, callee, args, call_args, call_results),
                };
                lowering.try_call(status, call_results, *success, cleanup.as_ref(), *sites);
            } else {
                lowering.terminate(term);
            }
        }
        lowering.builder.seal_all_blocks();
        lowering.builder.finalize();
        define(&mut object, symbols[index], &mut context)
            .map_err(|error| codegen(format_args!("{}: {error}", FunctionId(index))))?;
        object.clear_context(&mut context);
    }
    object.finish().emit().map_err(codegen)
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
}

impl<'a, 'b> Lowering<'a, 'b> {
    fn new(body: &'a Body, mut builder: FunctionBuilder<'b>) -> Self {
        let blocks: Vec<_> = body.blocks.iter().map(|_| builder.create_block()).collect();
        let entry = blocks[0];
        builder.append_block_params_for_function_params(entry);
        let [args, results, failure] = *builder.block_params(entry) else {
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
        };
        lowering.read_words(args, &body.blocks[0].params);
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
        let call = self
            .builder
            .ins()
            .call(callee, &[arg_slot, result_slot, self.failure]);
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
        status: Value,
        result_slot: Value,
        success: super::BlockId,
        cleanup: Option<&Edge>,
        sites: Option<SiteShift>,
    ) {
        let unpack = self.builder.create_block();
        let failure = self.builder.create_block();
        self.builder.ins().brif(status, failure, &[], unpack, &[]);
        self.builder.switch_to_block(failure);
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
            self.builder.ins().jump(self.blocks[cleanup.target.1], &[]);
        } else {
            self.builder.ins().return_(&[status]);
        }

        // Only success has initialized staging. Pass the decoded values
        // along the edge, leaving the destination's SSA block params intact.
        self.builder.switch_to_block(unpack);
        let mut offset = 0;
        let args: Vec<BlockArg> = self.body.blocks[success.1]
            .params
            .iter()
            .flat_map(|&id| self.read_value(result_slot, &mut offset, id).parts())
            .map(Into::into)
            .collect();
        self.builder.ins().jump(self.blocks[success.1], &args);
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
                let (raw, failed) = checked(&mut self.builder, op, scalar(lhs), scalar(rhs));
                flag = Some(failed);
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

    fn edge_args(&self, edge: &Edge) -> Vec<BlockArg> {
        edge.args
            .iter()
            .flat_map(|&id| self.value(id).parts())
            .map(Into::into)
            .collect()
    }

    fn terminate(&mut self, term: &Terminator) {
        if let Some(edge) = self.passed.take() {
            let args = self.edge_args(edge);
            self.builder.ins().jump(self.blocks[edge.target.1], &args);
            return;
        }
        match term {
            Terminator::TryCall { .. } => unreachable!("checked calls need object declarations"),
            Terminator::Jump(edge) => {
                let args = self.edge_args(edge);
                self.builder.ins().jump(self.blocks[edge.target.1], &args);
            }
            Terminator::Branch(cond, yes, no) => {
                // Each edge knows the condition.
                let id = *cond;
                let cond = self.value(id).scalar();
                let [yes_args, no_args] = [(yes, true), (no, false)].map(|(edge, taken)| {
                    if edge.args.contains(&id) {
                        self.values[id.1] = Some(self.known(taken));
                    }
                    self.edge_args(edge)
                });
                self.values[id.1] = Some(Repr::Scalar(cond));
                self.builder.ins().brif(
                    cond,
                    self.blocks[yes.target.1],
                    &yes_args,
                    self.blocks[no.target.1],
                    &no_args,
                );
            }
            Terminator::Return(values) => {
                self.write_words(self.results, values);
                let status = self.builder.ins().iconst(I32, 0);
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
                self.builder.ins().jump(self.blocks[cleanup.target.1], &[]);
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
