//! Textual LLVM lowering for the private native CPU v1 object convention.
//! The caller must admit buffers and helpers and supply private writable staging.

mod lanes;
use super::*;
use std::fmt::{self, Write};

pub(crate) mod toolchain;

#[cfg(all(test, target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
pub(crate) mod tests;

const TARGET: &str = "x86_64-pc-linux-gnu";
const DATA_LAYOUT: &str =
    "e-m:e-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-f80:128-n8:16:32:64-S128";
const FUNCTION_PREFIX: &str = "tessera_fn_";
const BUFFER: &str = "{ i64, i64 }";
const START: &str = "start";
const END: &str = "end";

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct InvalidExternalSymbol(String);

impl fmt::Display for InvalidExternalSymbol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid native external symbol {:?}", self.0)
    }
}

impl std::error::Error for InvalidExternalSymbol {}

pub(crate) fn emit(
    module: Verified<'_>,
    admitted: &[(&str, &Signature)],
) -> Result<String, InvalidExternalSymbol> {
    let mut ir = String::new();
    writeln!(ir, "target datalayout = \"{DATA_LAYOUT}\"").unwrap();
    writeln!(ir, "target triple = \"{TARGET}\"\n").unwrap();
    for math in ["add", "sub", "mul"] {
        writeln!(
            ir,
            "declare {{ i64, i1 }} @llvm.s{math}.with.overflow.i64(i64, i64)"
        )
        .unwrap();
    }
    ir.push_str("declare void @llvm.trap()\n");
    for what in [START, END] {
        writeln!(ir, "declare void @llvm.lifetime.{what}.p0(ptr)").unwrap();
    }
    if !module.recursive.is_empty() {
        writeln!(ir, "declare i32 @{}(ptr, ptr, ptr, ptr)", groups::ENTER).unwrap();
    }
    // Bind the C library's functions, as the reference's methods do. The call
    // sites are `nobuiltin` so LLVM cannot fold, vectorize or
    // replace them with its own approximation of the libcall.
    let libm = module.libm();
    for (symbol, &(ty, arity)) in &libm {
        let ty = llvm_type(ty);
        let params = vec![ty; arity].join(", ");
        writeln!(ir, "declare {ty} @{symbol}({params})").unwrap();
    }
    if module.uses(|op| matches!(op, Op::CheckedSqrt(_))) {
        ir.push_str("declare double @llvm.sqrt.f64(double)\n");
        ir.push_str("declare float @llvm.sqrt.f32(float)\n");
    }

    let symbols = module
        .functions
        .iter()
        .enumerate()
        .map(|(id, function)| {
            if function.body.is_some() {
                return Ok(format!("{FUNCTION_PREFIX}{id}"));
            }
            let name = &function.name;
            let mut bytes = name.strip_suffix("_v1").unwrap_or_default().bytes();
            if bytes
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
                && bytes.all(|c| c.is_ascii_alphanumeric() || c == b'_')
                && !name.starts_with(FUNCTION_PREFIX)
                && admitted.contains(&(name.as_str(), &function.signature))
            {
                Ok(rows::symbol(name).to_owned())
            } else {
                Err(InvalidExternalSymbol(name.clone()))
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut texts = Vec::new();
    let mut crossings = vec![vec![]; module.functions.len()];
    let trial = crate::native_ssa::clif::Plan::new(module, module.functions.iter().position(|f| f.body.is_some()).unwrap()).is_some();
    let called: std::collections::BTreeSet<usize> = module.functions.iter().filter_map(|function| function.body.as_ref()).flat_map(|body| &body.blocks).filter_map(|block| match &block.exit.as_ref().unwrap().term {
        Terminator::TryCall { callee, .. } => Some(callee.0),
        _ => None,
    }).collect();
    if trial {
        ir.push_str("declare i32 @nc_large_on_v1(ptr, ptr, ptr)\n");
        for (id, function) in module.functions.iter().enumerate() {
            if function.body.is_some() {
                writeln!(ir, "declare i32 @tessera_wide_{id}(ptr, ptr, ptr, i64)").unwrap();
            }
        }
    }
    // Names that spell different keys share a symbol.
    let mut declared = std::collections::BTreeSet::new();
    for (id, (function, symbol)) in module.functions.iter().zip(&symbols).enumerate() {
        if let Some(body) = &function.body {
            let from = ir.len();
            let mut emitter_entries = vec![];
            writeln!(
                ir,
                "\ndefine i32 @{symbol}(ptr %args, ptr %results, ptr %failure) \"probe-stack\"=\"inline-asm\" {{"
            )
            .unwrap();
            FunctionEmitter {
                ir: &mut ir,
                body,
                module,
                symbols: &symbols,
                texts: &mut texts,
                traps: false,
                plan: crate::native_ssa::clif::Plan::new(module, id),
                id,
                entries: &mut emitter_entries,
                frame: 1,
                started: !called.contains(&id) && id != 0,
            }
            .emit();
            ir.push_str("}\n");
            let most = emitter_entries.iter().map(|(_, _, ids)| word_count(&ids.iter().map(|id: &ValueId| body.value_types[id.1]).collect::<Vec<_>>())).max().unwrap_or(1);
            let text = ir.split_off(from).replace("FRAMEWORDS", &most.max(1).to_string());
            ir.push_str(&text);
            crossings[id] = emitter_entries;
        } else if declared.insert(symbol) {
            lanes::declare(&mut ir, symbol);
        }
    }
    if trial {
        *crate::native_ssa::clif::CROSSINGS.lock().unwrap() = Some(crossings);
    }
    for (index, text) in texts.iter().enumerate() {
        write!(
            ir,
            "\n@text.{index} = private unnamed_addr constant [{} x i8] c\"",
            text.len()
        )
        .unwrap();
        for byte in text.iter() {
            write!(ir, "\\{byte:02X}").unwrap();
        }
        ir.push_str("\"\n");
    }
    if !libm.is_empty() {
        ir.push_str("\nattributes #0 = { nobuiltin }\n");
    }
    Ok(ir)
}

fn scalar_type(scalar: Scalar) -> &'static str {
    match scalar {
        Scalar::I64 => "i64",
        Scalar::F32 => "float",
        Scalar::F64 => "double",
        Scalar::Bool => "i1",
        Scalar::Utf8 | Scalar::Rows | Scalar::Byte => unreachable!("opaque storage"),
    }
}

fn llvm_type(ty: Type) -> &'static str {
    match ty {
        Type::Scalar(scalar) => scalar_type(scalar),
        Type::Buffer(_) => BUFFER,
    }
}

fn word_count(types: &[Type]) -> usize {
    types
        .iter()
        .map(|ty| match ty {
            Type::Scalar(_) => 1,
            Type::Buffer(_) => 2,
        })
        .sum()
}

fn edge_name(block: usize, index: usize) -> String {
    format!("edge{block}_{index}")
}

fn success_name(block: usize) -> String {
    format!("success{block}")
}

struct Name(ValueId);

impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "%v{}", self.0.1)
    }
}

struct FunctionEmitter<'a, 'm> {
    ir: &'a mut String,
    body: &'m Body,
    module: Verified<'m>,
    symbols: &'a [String],
    /// Static bytes, defined after every function as `@text.N`.
    texts: &'a mut Vec<std::sync::Arc<[u8]>>,
    /// Whether a call can branch to the block that traps.
    traps: bool,
    plan: Option<crate::native_ssa::clif::Plan>,
    id: usize,
    entries: &'a mut Vec<(usize, usize, Vec<ValueId>)>,
    /// Numbers for names.
    frame: usize,
    /// Whether only the runtime calls this function.
    started: bool,
}

impl FunctionEmitter<'_, '_> {
    fn ty(&self, value: ValueId) -> Type {
        self.body.value_types[value.1]
    }

    fn emit(&mut self) {
        let mut incoming = vec![Vec::new(); self.body.blocks.len()];
        for (block, body) in self.body.blocks.iter().enumerate() {
            let term = &body.exit.as_ref().unwrap().term;
            for (index, edge) in term.edges().enumerate() {
                incoming[edge.target.1].push((edge_name(block, index), Some(edge)));
            }
            if let Terminator::TryCall { success, .. } = term {
                incoming[success.1].push((success_name(block), None));
            }
        }

        for (index, block) in self.body.blocks.iter().enumerate() {
            writeln!(self.ir, "bb{index}:").unwrap();
            if index == 0 {
                self.call_slots();
                self.unpack("%args", &block.params, "");
                if self.plan.is_some() && self.started {
                    writeln!(self.ir, "  %start.on = call i32 @nc_large_on_v1(ptr null, ptr null, ptr null)\n  %start.over = icmp ne i32 %start.on, 0\n  br i1 %start.over, label %start.cross, label %start.go\nstart.cross:\n  %start.status = call i32 @tessera_wide_{}(ptr %args, ptr %results, ptr %failure, i64 0)\n  ret i32 %start.status\nstart.go:", self.id).unwrap();
                }
            } else {
                for (position, &param) in block.params.iter().enumerate() {
                    write!(
                        self.ir,
                        "  {} = phi {} ",
                        Name(param),
                        llvm_type(self.ty(param))
                    )
                    .unwrap();
                    for (i, (label, edge)) in incoming[index].iter().enumerate() {
                        if i != 0 {
                            self.ir.push_str(", ");
                        }
                        if let Some(edge) = edge {
                            write!(self.ir, "[ {}, %{label} ]", Name(edge.args[position])).unwrap();
                        } else {
                            write!(self.ir, "[ {}.{label}, %{label} ]", Name(param)).unwrap();
                        }
                    }
                    self.ir.push('\n');
                }
            }
            for (instruction, op) in block.instructions.iter().enumerate() {
                self.instruction(op, &format!("b{index}i{instruction}"));
                if self.plan.is_some()
                    && let Op::Call(callee, _) = &op.op
                    && ["nc_effect_", "nc_task_", "nc_net_"].iter().any(|kind| self.module.functions[callee.0].name.starts_with(kind))
                {
                    let key = format!("e{index}i{instruction}");
                    writeln!(self.ir, "  %{key}.on = call i32 @nc_large_on_v1(ptr null, ptr null, ptr null)\n  %{key}.over = icmp ne i32 %{key}.on, 0\n  br i1 %{key}.over, label %{key}.cross, label %{key}.go\n{key}.cross:").unwrap();
                    let ids = self.plan.as_ref().unwrap().live(self.body, index, instruction + 1);
                    self.go_over(&key, index, instruction + 4, ids, None);
                    writeln!(self.ir, "{key}.go:").unwrap();
                }
            }
            self.terminator(index, &block.exit.as_ref().unwrap().term);
        }
        // LLVM would merge a block for each call too, but only after many passes.
        if self.traps {
            self.ir
                .push_str("badstatus:\n  call void @llvm.trap()\n  unreachable\n");
        }
    }

    /// Say where the slots of a call are in use, so that LLVM gives the same
    /// stack to calls that are not live together (bn-1evza). One area for all
    /// calls would do that too, but LLVM could then not remove the slots of a call
    /// that it expands, which made `tstat` 10% slower.
    fn mark(&mut self, what: &str, slots: &[&str]) {
        for slot in slots.iter().filter(|slot| **slot != NO_SLOT) {
            writeln!(self.ir, "  call void @llvm.lifetime.{what}.p0(ptr {slot})").unwrap();
        }
    }

    /// Store what is live and go on in the general copy. The words of `given`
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
        writeln!(self.ir, "  %{key}.crossed = call i32 @tessera_wide_{}(ptr %frame, ptr %results, ptr %failure, i64 {})\n  ret i32 %{key}.crossed", self.id, self.entries.len()).unwrap();
    }

    fn call_slots(&mut self) {
        if self.plan.is_some() {
            self.ir.push_str("  %frame = alloca i64, i64 FRAMEWORDS, align 8\n");
        }
        // Calls without an edge for a failure cannot fail, so nothing reads this.
        writeln!(self.ir, "  %no.failure = alloca i64, i64 3, align 8").unwrap();
        // Allocate once per call site in the entry, including calls on backedges.
        for (block, body) in self.body.blocks.iter().enumerate() {
            for (index, instruction) in body.instructions.iter().enumerate() {
                let Op::Call(callee, _) = &instruction.op else {
                    continue;
                };
                self.allocate_call(*callee, &format!("b{block}i{index}"));
            }
            if let Terminator::TryCall { callee, .. } = body.exit.as_ref().unwrap().term {
                self.allocate_call(callee, &format!("try{block}"));
            }
        }
    }

    fn allocate_call(&mut self, callee: FunctionId, key: &str) {
        let signature = &self.module.functions[callee.0].signature;
        for (kind, count) in [
            ("args", word_count(&signature.params)),
            ("results", word_count(&signature.results)),
        ] {
            if count != 0 {
                writeln!(
                    self.ir,
                    "  %{key}.{kind} = alloca i64, i64 {count}, align 8"
                )
                .unwrap();
            }
        }
    }

    fn read_word(&mut self, base: &str, index: usize, name: &str) {
        writeln!(
            self.ir,
            "  {name}.ptr = getelementptr i64, ptr {base}, i64 {index}"
        )
        .unwrap();
        writeln!(self.ir, "  {name} = load i64, ptr {name}.ptr, align 8").unwrap();
    }

    fn write_word(&mut self, base: &str, index: usize, name: &str, word: &str) {
        writeln!(
            self.ir,
            "  {name} = getelementptr i64, ptr {base}, i64 {index}"
        )
        .unwrap();
        writeln!(self.ir, "  store i64 {word}, ptr {name}, align 8").unwrap();
    }

    /// Write `[site, lane count, lanes...]`; an absent lane is a zero word.
    fn record(&mut self, block: usize, site: SiteId, lanes: &[ValueId]) {
        let mut words = vec![site.0.to_string(), lanes.len().to_string()];
        words.extend(lanes.iter().map(|&lane| Name(lane).to_string()));
        if lanes.is_empty() {
            words.push("0".into());
        }
        assert!(words.len() <= FAILURE_WORDS, "verified failure lanes");
        for (index, word) in words.into_iter().enumerate() {
            let name = match index {
                0 => format!("%fail{block}.site"),
                1 => format!("%fail{block}.count"),
                _ => format!("%fail{block}.lane{}", index - 2),
            };
            self.write_word("%failure", index, &name, &word);
        }
    }

    fn unpack(&mut self, base: &str, values: &[ValueId], suffix: &str) {
        let mut word = 0;
        for &id in values {
            let value = format!("{}{suffix}", Name(id));
            match self.ty(id) {
                Type::I64 => self.read_word(base, word, &value),
                ty => {
                    self.read_word(base, word, &format!("{value}.word"));
                    match ty {
                        Type::Buffer(_) => {
                            self.read_word(base, word + 1, &format!("{value}.len"));
                            writeln!(self.ir, "  {value}.addr = insertvalue {BUFFER} zeroinitializer, i64 {value}.word, 0").unwrap();
                            writeln!(
                                self.ir,
                                "  {value} = insertvalue {BUFFER} {value}.addr, i64 {value}.len, 1"
                            )
                            .unwrap();
                            word += 1;
                        }
                        Type::F32 => {
                            writeln!(self.ir, "  {value}.bits = trunc i64 {value}.word to i32")
                                .unwrap();
                            writeln!(self.ir, "  {value} = bitcast i32 {value}.bits to float")
                                .unwrap();
                        }
                        Type::F64 => {
                            writeln!(self.ir, "  {value} = bitcast i64 {value}.word to double")
                                .unwrap()
                        }
                        Type::BOOL => {
                            writeln!(self.ir, "  {value} = trunc i64 {value}.word to i1").unwrap()
                        }
                        Type::I64 | Type::Scalar(Scalar::Utf8 | Scalar::Rows | Scalar::Byte) => {
                            unreachable!()
                        }
                    }
                }
            }
            word += 1;
        }
    }

    fn pack(&mut self, base: &str, key: &str, values: &[ValueId]) {
        let mut word = 0;
        for &id in values {
            let value = Name(id);
            let name = format!("%{key}.word{word}");
            let ty = self.ty(id);
            match ty {
                Type::I64 => {
                    self.write_word(base, word, &format!("{name}.ptr"), &value.to_string());
                    word += 1;
                    continue;
                }
                Type::Buffer(_) => {
                    writeln!(self.ir, "  {name} = extractvalue {BUFFER} {value}, 0").unwrap();
                    let len = format!("%{key}.word{}", word + 1);
                    writeln!(self.ir, "  {len} = extractvalue {BUFFER} {value}, 1").unwrap();
                    self.write_word(base, word + 1, &format!("{len}.ptr"), &len);
                }
                Type::F32 => {
                    writeln!(self.ir, "  {name}.bits = bitcast float {value} to i32").unwrap();
                    writeln!(self.ir, "  {name} = zext i32 {name}.bits to i64").unwrap();
                }
                Type::F64 => writeln!(self.ir, "  {name} = bitcast double {value} to i64").unwrap(),
                Type::BOOL => writeln!(self.ir, "  {name} = zext i1 {value} to i64").unwrap(),
                Type::Scalar(Scalar::Utf8 | Scalar::Rows | Scalar::Byte) => {
                    unreachable!("opaque storage")
                }
            }
            self.write_word(base, word, &format!("{name}.ptr"), &name);
            word += match ty {
                Type::Buffer(_) => 2,
                Type::Scalar(_) => 1,
            };
        }
    }

    fn constant(&mut self, constant: Constant, result: ValueId) {
        let rhs = match constant {
            Constant::I64(value) => format!("or i64 0, {value}"),
            Constant::Bool(value) => format!("or i1 false, {value}"),
            Constant::F32(bits) => format!("bitcast i32 {bits} to float"),
            Constant::F64(bits) => format!("bitcast i64 {bits} to double"),
        };
        writeln!(self.ir, "  {} = {rhs}", Name(result)).unwrap();
    }

    fn instruction(&mut self, instruction: &Instruction, key: &str) {
        let results = &instruction.results;
        match &instruction.op {
            Op::Const(value) => self.constant(*value, results[0]),
            Op::Padding(scalar) => self.constant(Constant::zero(*scalar), results[0]),
            Op::Text(_) | Op::Bytes(_) => {
                let content: std::sync::Arc<[u8]> = match &instruction.op {
                    Op::Text(text) => text.as_bytes().into(),
                    Op::Bytes(bytes) => bytes.clone(),
                    _ => unreachable!("matched above"),
                };
                let result = Name(results[0]);
                let global = self.texts.len();
                writeln!(
                    self.ir,
                    "  {result}.addr = insertvalue {BUFFER} zeroinitializer, i64 ptrtoint (ptr @text.{global} to i64), 0"
                )
                .unwrap();
                writeln!(
                    self.ir,
                    "  {result} = insertvalue {BUFFER} {result}.addr, i64 {}, 1",
                    content.len()
                )
                .unwrap();
                self.texts.push(content);
            }
            Op::EmptyText | Op::EmptySpan | Op::EmptyRows | Op::EmptyBytes | Op::EmptyOwner(_) => {
                writeln!(
                    self.ir,
                    "  {} = insertvalue {BUFFER} zeroinitializer, i64 0, 0",
                    Name(results[0])
                )
                .unwrap()
            }
            Op::Checked(op, lhs, rhs) => self.checked(*op, *lhs, *rhs, results),
            Op::CheckedExp(_) | Op::CheckedHypot(..) => {
                let ty = self.ty(results[0]);
                let (symbol, args) = instruction.op.libm(ty).expect("C library operation");
                let args = args
                    .iter()
                    .map(|&x| format!("{} {}", llvm_type(ty), Name(x)));
                let args = args.collect::<Vec<_>>().join(", ");
                self.float_call(ty, &format!("@{symbol}({args}) #0"), results);
            }
            Op::CheckedSqrt(x) => {
                let ty = self.ty(*x);
                let bits = if ty == Type::F32 { 32 } else { 64 };
                let call = format!("@llvm.sqrt.f{bits}({} {})", llvm_type(ty), Name(*x));
                self.float_call(ty, &call, results);
            }
            Op::SignBit(x) => {
                let (value, ty) = (Name(results[0]), self.ty(*x));
                let bits = if ty == Type::F32 { "i32" } else { "i64" };
                writeln!(
                    self.ir,
                    "  {value}.bits = bitcast {} {} to {bits}\n  {value} = icmp slt {bits} {value}.bits, 0",
                    llvm_type(ty),
                    Name(*x)
                )
                .unwrap();
            }
            Op::CheckedFloatToI64(argument) => {
                let [value, failed] = results.as_slice() else {
                    unreachable!("verified checked conversion")
                };
                let (value, failed, x) = (Name(*value), Name(*failed), Name(*argument));
                // `fptosi` is poison out of range, so convert a safe value.
                // The bounds are -2^63 and 2^63, exact at both widths.
                let ty = llvm_type(self.ty(*argument));
                writeln!(
                    self.ir,
                    "  {value}.above = fcmp oge {ty} {x}, 0xC3E0000000000000
  {value}.below = fcmp olt {ty} {x}, 0x43E0000000000000
  {value}.range = and i1 {value}.above, {value}.below
  {value}.safe = select i1 {value}.range, {ty} {x}, {ty} zeroinitializer
  {value}.raw = fptosi {ty} {value}.safe to i64
  {value}.back = sitofp i64 {value}.raw to {ty}
  {value}.integral = fcmp oeq {ty} {value}.back, {x}
  {value}.exact = and i1 {value}.range, {value}.integral
  {failed} = xor i1 {value}.exact, true
  {value} = select i1 {failed}, i64 0, i64 {value}.raw"
                )
                .unwrap();
            }
            Op::I64ToF64(value) | Op::I64ToF32(value) => writeln!(
                self.ir,
                "  {} = sitofp i64 {} to {}",
                Name(results[0]),
                Name(*value),
                if matches!(instruction.op, Op::I64ToF32(_)) {
                    "float"
                } else {
                    "double"
                }
            )
            .unwrap(),
            Op::F32ToF64(value) => {
                let (result, value) = (Name(results[0]), Name(*value));
                writeln!(self.ir, "  {result} = fpext float {value} to double").unwrap();
            }
            Op::CheckedF64ToF32(argument) => {
                let [value, failed] = [Name(results[0]), Name(results[1])];
                let x = Name(*argument);
                writeln!(self.ir, "  {value}.raw = fptrunc double {x} to float").unwrap();
                self.nonfinite(&value, &failed, Type::F32);
                writeln!(
                    self.ir,
                    "  {value} = select i1 {failed}, float 0.0, float {value}.raw"
                )
                .unwrap();
            }
            Op::WrapAdd(lhs, rhs)
            | Op::WrapSub(lhs, rhs)
            | Op::WrapMul(lhs, rhs)
            | Op::BitAnd(lhs, rhs) => {
                let mnemonic = match instruction.op {
                    Op::WrapAdd(..) => "add",
                    Op::WrapSub(..) => "sub",
                    Op::WrapMul(..) => "mul",
                    Op::BitAnd(..) => "and",
                    _ => unreachable!(),
                };
                writeln!(
                    self.ir,
                    "  {} = {mnemonic} i64 {}, {}",
                    Name(results[0]),
                    Name(*lhs),
                    Name(*rhs)
                )
                .unwrap();
            }
            Op::Compare(cmp, lhs, rhs) => {
                let ty = self.ty(*lhs);
                let pred = cmp.name();
                let predicate = match (ty, cmp) {
                    (Type::F32 | Type::F64, _) => format!("fcmp o{pred}"),
                    (_, Compare::Eq | Compare::Ne) => format!("icmp {pred}"),
                    _ => format!("icmp s{pred}"),
                };
                writeln!(
                    self.ir,
                    "  {} = {predicate} {} {}, {}",
                    Name(results[0]),
                    llvm_type(ty),
                    Name(*lhs),
                    Name(*rhs)
                )
                .unwrap();
            }
            Op::Select(cond, yes, no) => {
                let ty = llvm_type(self.ty(*yes));
                writeln!(
                    self.ir,
                    "  {} = select i1 {}, {ty} {}, {ty} {}",
                    Name(results[0]),
                    Name(*cond),
                    Name(*yes),
                    Name(*no)
                )
                .unwrap();
            }
            Op::Len(buffer) => writeln!(
                self.ir,
                "  {} = extractvalue {BUFFER} {}, 1",
                Name(results[0]),
                Name(*buffer)
            )
            .unwrap(),
            Op::Load(buffer, index) => self.memory(*buffer, *index, None, results, key),
            Op::Store(buffer, index, value) => {
                self.memory(*buffer, *index, Some(*value), results, key)
            }
            Op::Call(callee, args) => self.call(*callee, args, results, key),
        }
    }

    /// Call a binary64 function and flag a non-finite result.
    fn float_call(&mut self, ty: Type, call: &str, results: &[ValueId]) {
        let [value, failed] = results else {
            unreachable!("verified checked floating-point call")
        };
        let (value, failed, llvm) = (Name(*value), Name(*failed), llvm_type(ty));
        writeln!(self.ir, "  {value}.raw = call {llvm} {call}").unwrap();
        self.nonfinite(&value, &failed, ty);
        writeln!(
            self.ir,
            "  {value} = select i1 {failed}, {llvm} zeroinitializer, {llvm} {value}.raw"
        )
        .unwrap();
    }

    fn checked(&mut self, op: Math, lhs: ValueId, rhs: ValueId, results: &[ValueId]) {
        let [value, failed] = results else {
            unreachable!("verified checked arithmetic")
        };
        let ty = self.ty(lhs);
        let (value, failed, lhs, rhs) = (Name(*value), Name(*failed), Name(lhs), Name(rhs));
        let llvm = llvm_type(ty);
        let math = op.name();
        match (ty, op) {
            (Type::I64, Math::Div) => {
                // Both invalid divisors must be replaced before evaluating sdiv.
                writeln!(self.ir, "  {value}.zero = icmp eq i64 {rhs}, 0").unwrap();
                writeln!(self.ir, "  {value}.min = icmp eq i64 {lhs}, {}", i64::MIN).unwrap();
                writeln!(self.ir, "  {value}.negone = icmp eq i64 {rhs}, -1").unwrap();
                writeln!(
                    self.ir,
                    "  {value}.overflow = and i1 {value}.min, {value}.negone"
                )
                .unwrap();
                writeln!(self.ir, "  {failed} = or i1 {value}.zero, {value}.overflow").unwrap();
                writeln!(
                    self.ir,
                    "  {value}.divisor = select i1 {failed}, i64 1, i64 {rhs}"
                )
                .unwrap();
                writeln!(self.ir, "  {value}.raw = sdiv i64 {lhs}, {value}.divisor").unwrap();
            }
            (Type::I64, _) => {
                let pair = "{ i64, i1 }";
                writeln!(self.ir, "  {value}.pair = call {pair} @llvm.s{math}.with.overflow.i64(i64 {lhs}, i64 {rhs})").unwrap();
                writeln!(
                    self.ir,
                    "  {value}.raw = extractvalue {pair} {value}.pair, 0"
                )
                .unwrap();
                writeln!(self.ir, "  {failed} = extractvalue {pair} {value}.pair, 1").unwrap();
            }
            _ => {
                // No fast-math flags or contraction.
                writeln!(self.ir, "  {value}.raw = f{math} {llvm} {lhs}, {rhs}").unwrap();
                self.nonfinite(&value, &failed, ty);
            }
        }
        writeln!(
            self.ir,
            "  {value} = select i1 {failed}, {llvm} zeroinitializer, {llvm} {value}.raw"
        )
        .unwrap();
    }

    /// All-ones exponent detects infinities and NaNs in `{value}.raw`
    /// without treating either as impossible.
    fn nonfinite(&mut self, value: &Name, failed: &Name, ty: Type) {
        let (llvm, bits, mask) = match ty {
            Type::F32 => ("float", "i32", 0x7f80_0000_u64),
            Type::F64 => ("double", "i64", 0x7ff0_0000_0000_0000),
            _ => unreachable!("verified floating result"),
        };
        writeln!(
            self.ir,
            "  {value}.bits = bitcast {llvm} {value}.raw to {bits}"
        )
        .unwrap();
        writeln!(self.ir, "  {value}.exp = and {bits} {value}.bits, {mask}").unwrap();
        writeln!(self.ir, "  {failed} = icmp eq {bits} {value}.exp, {mask}").unwrap();
    }

    fn memory(
        &mut self,
        buffer: ValueId,
        index: ValueId,
        store: Option<ValueId>,
        results: &[ValueId],
        key: &str,
    ) {
        let Type::Buffer(element) = self.ty(buffer) else {
            unreachable!("verified buffer")
        };
        let failed = Name(*results.last().unwrap());
        let (buffer, index) = (Name(buffer), Name(index));
        // An admitted count fits signed i64. Unsigned comparison therefore
        // rejects both negative indices and indices at or above the count.
        writeln!(
            self.ir,
            "  %{key}.count = extractvalue {BUFFER} {buffer}, 1"
        )
        .unwrap();
        writeln!(self.ir, "  {failed} = icmp uge i64 {index}, %{key}.count").unwrap();
        writeln!(
            self.ir,
            "  br i1 {failed}, label %{key}.invalid, label %{key}.access"
        )
        .unwrap();
        writeln!(self.ir, "{key}.access:").unwrap();
        let (storage, align) = match element {
            Scalar::Bool => ("i8", 1),
            Scalar::Utf8 | Scalar::Rows | Scalar::Byte => unreachable!("opaque storage"),
            Scalar::F32 => ("float", 4),
            Scalar::I64 | Scalar::F64 => (scalar_type(element), 8),
        };
        writeln!(
            self.ir,
            "  %{key}.address = extractvalue {BUFFER} {buffer}, 0"
        )
        .unwrap();
        writeln!(
            self.ir,
            "  %{key}.base = inttoptr i64 %{key}.address to ptr"
        )
        .unwrap();
        writeln!(
            self.ir,
            "  %{key}.ptr = getelementptr {storage}, ptr %{key}.base, i64 {index}"
        )
        .unwrap();
        if let Some(value) = store {
            let value = Name(value);
            let stored = if element == Scalar::Bool {
                writeln!(self.ir, "  %{key}.byte = zext i1 {value} to i8").unwrap();
                format!("%{key}.byte")
            } else {
                value.to_string()
            };
            writeln!(
                self.ir,
                "  store {storage} {stored}, ptr %{key}.ptr, align {align}"
            )
            .unwrap();
        } else if element == Scalar::Bool {
            writeln!(self.ir, "  %{key}.byte = load i8, ptr %{key}.ptr, align 1").unwrap();
            writeln!(self.ir, "  %{key}.loaded = trunc i8 %{key}.byte to i1").unwrap();
        } else {
            writeln!(
                self.ir,
                "  %{key}.loaded = load {storage}, ptr %{key}.ptr, align {align}"
            )
            .unwrap();
        }
        writeln!(self.ir, "  br label %{key}.continue\n{key}.invalid:\n  br label %{key}.continue\n{key}.continue:").unwrap();
        if store.is_none() {
            let ty = scalar_type(element);
            writeln!(self.ir, "  {} = phi {ty} [ %{key}.loaded, %{key}.access ], [ zeroinitializer, %{key}.invalid ]", Name(results[0])).unwrap();
        }
    }

    fn call(&mut self, callee: FunctionId, args: &[ValueId], results: &[ValueId], key: &str) {
        let args_ptr = slot(key, "args", args);
        let results_ptr = slot(key, "results", results);
        self.mark(START, &[&args_ptr, &results_ptr]);
        self.pack(&args_ptr, key, args);
        let symbol = lanes::callee(&self.symbols[callee.0]);
        writeln!(self.ir, "  %{key}.status = call i32 @{symbol}(ptr {args_ptr}, ptr {results_ptr}, ptr %no.failure)").unwrap();
        self.mark(END, &[&args_ptr]);
        // Verified calls are infallible. An admitted external violating that
        // contract must not cause a read from uninitialized result storage.
        writeln!(self.ir, "  %{key}.ok = icmp eq i32 %{key}.status, 0").unwrap();
        writeln!(
            self.ir,
            "  br i1 %{key}.ok, label %{key}.success, label %badstatus\n{key}.success:"
        )
        .unwrap();
        self.traps = true;
        self.unpack(&results_ptr, results, "");
        self.mark(END, &[&results_ptr]);
    }

    fn try_call(
        &mut self,
        block: usize,
        callee: FunctionId,
        args: &[ValueId],
        next: BlockId,
        cleanup: bool,
        sites: Option<SiteShift>,
    ) {
        let key = format!("try{block}");
        let edge = success_name(block);
        let results = &self.body.blocks[next.1].params;
        let args_ptr = slot(&key, "args", args);
        let results_ptr = slot(&key, "results", results);
        self.mark(START, &[&args_ptr, &results_ptr]);
        self.pack(&args_ptr, &key, args);
        let symbol = &self.symbols[callee.0];
        // A call from outside moves to the stack for recursion.
        let own = self.module.is_recursive(next.0);
        let (symbol, callee) = if self.module.is_recursive(callee) && !own {
            (groups::ENTER, format!("ptr @{symbol}, "))
        } else {
            (symbol.as_str(), String::new())
        };
        // Internal callees share the global site table and the failure record.
        // On failure no caller reads staging or publishes a result.
        writeln!(
            self.ir,
            "  %{key}.status = call i32 @{symbol}({callee}ptr {args_ptr}, ptr {results_ptr}, ptr %failure)"
        )
        .unwrap();
        self.mark(END, &[&args_ptr]);
        writeln!(self.ir, "  %{key}.ok = icmp eq i32 %{key}.status, 0").unwrap();
        writeln!(
            self.ir,
            "  br i1 %{key}.ok, label %{edge}, label %{key}.failed"
        )
        .unwrap();
        writeln!(self.ir, "{key}.failed:").unwrap();
        if let Some(plan) = &self.plan {
            let mut ids = results.clone();
            ids.extend(plan.live_in(next.1).iter().filter(|id| !results.contains(id)));
            writeln!(self.ir, "  %{key}.large = icmp eq i32 %{key}.status, 2\n  br i1 %{key}.large, label %{key}.over, label %{key}.notover\n{key}.over:").unwrap();
            self.go_over(&format!("{key}.x"), next.1, 1, ids, Some((&results_ptr, results.len())));
            writeln!(self.ir, "{key}.notover:").unwrap();
        }
        self.mark(END, &[&results_ptr]);
        if let Some(sites) = sites.filter(|sites| sites.delta() != 0) {
            let (from, delta) = (sites.from.0, sites.delta());
            writeln!(
                self.ir,
                "  %{key}.site = load i64, ptr %failure\n  %{key}.own = icmp uge i64 %{key}.site, {from}\n  %{key}.shift = select i1 %{key}.own, i64 {delta}, i64 0\n  %{key}.named = add i64 %{key}.site, %{key}.shift\n  store i64 %{key}.named, ptr %failure"
            )
            .unwrap();
        }
        if cleanup {
            writeln!(self.ir, "  br label %{}", edge_name(block, 0)).unwrap();
        } else {
            writeln!(self.ir, "  ret i32 %{key}.status").unwrap();
        }
        writeln!(self.ir, "{edge}:").unwrap();
        self.unpack(&results_ptr, results, &format!(".{edge}"));
        self.mark(END, &[&results_ptr]);
        writeln!(self.ir, "  br label %{next}").unwrap();
    }

    fn terminator(&mut self, block: usize, term: &Terminator) {
        match term {
            Terminator::Jump(_) => {
                writeln!(self.ir, "  br label %{}", edge_name(block, 0)).unwrap()
            }
            Terminator::Branch(cond, _, _) if self.plan.as_ref().is_some_and(|plan| plan.check(&self.body.blocks[block]).is_some()) => {
                let plan = self.plan.as_ref().unwrap();
                let result = plan.check(&self.body.blocks[block]).unwrap();
                let (at, limit) = (self.body.blocks[block].instructions.len() - 1, plan.limit);
                let ids = plan.live(self.body, block, at);
                let mut failed = Name(*cond).to_string();
                if let Some(limit) = limit {
                    writeln!(self.ir, "  %x{block}.moved = add i64 {}, {limit}\n  %x{block}.beyond = icmp ugt i64 %x{block}.moved, {}\n  %x{block}.failed = or i1 {failed}, %x{block}.beyond", Name(result), 2 * limit).unwrap();
                    failed = format!("%x{block}.failed");
                }
                writeln!(self.ir, "  br i1 {failed}, label %x{block}.cross, label %{}\nx{block}.cross:", edge_name(block, 1)).unwrap();
                self.go_over(&format!("x{block}"), block, 0, ids, None);
            }
            Terminator::Branch(cond, _, _) => writeln!(
                self.ir,
                "  br i1 {}, label %{}, label %{}",
                Name(*cond),
                edge_name(block, 0),
                edge_name(block, 1)
            )
            .unwrap(),
            Terminator::TryCall {
                callee,
                args,
                success,
                cleanup,
                sites,
            } => {
                self.try_call(block, *callee, args, *success, cleanup.is_some(), *sites);
            }
            Terminator::Return(values) => {
                self.pack("%results", &format!("return{block}"), values);
                self.ir.push_str("  ret i32 0\n");
            }
            Terminator::Fail { .. } | Terminator::FailLanes { .. } => {
                let (site, lanes) = term.failure().expect("a failure");
                self.record(block, site, lanes);
                self.ir.push_str("  ret i32 1\n");
            }
            Terminator::Unwind { site, lanes, .. } => {
                self.record(block, *site, lanes);
                writeln!(self.ir, "  br label %{}", edge_name(block, 0)).unwrap()
            }
            Terminator::Resume => self.ir.push_str("  ret i32 1\n"),
        }
        // Each edge has its own LLVM predecessor even when both arms target
        // the same SSA block or the source terminator follows a split block.
        for (index, edge) in term.edges().enumerate() {
            writeln!(
                self.ir,
                "{}:\n  br label %{}",
                edge_name(block, index),
                edge.target
            )
            .unwrap();
        }
    }
}

/// What a call gets for arguments or results that it does not have.
const NO_SLOT: &str = "null";

fn slot(key: &str, name: &str, values: &[ValueId]) -> String {
    if values.is_empty() {
        NO_SLOT.into()
    } else {
        format!("%{key}.{name}")
    }
}
