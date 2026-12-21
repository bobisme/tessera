use cranelift::{
    codegen::ir::{BlockArg, Signature},
    native,
    prelude::*,
};
use tessera::composite::trial::{Cmp, Edge, End, Ir, Math, Op, Ty, V};
use types::{F64, I8, I64};

fn ty(t: Ty) -> Type {
    match t {
        Ty::I => I64,
        Ty::F => F64,
        Ty::Bool => I8,
    }
}

pub fn emit(ir: &Ir) -> Result<(Vec<u8>, String), String> {
    let mut flags = settings::builder();
    flags.set("opt_level", "speed").unwrap();
    let isa = native::builder()
        .map_err(str::to_string)?
        .finish(settings::Flags::new(flags))
        .map_err(|e| e.to_string())?;
    let mut ctx = codegen::Context::new();
    let cc = isa.default_call_conv();
    ctx.func.signature.call_conv = cc;
    ctx.func.signature.params.extend([AbiParam::new(I64); 3]);
    ctx.func.signature.returns.push(AbiParam::new(I64));
    let mut fb = FunctionBuilderContext::new();
    let mut b = FunctionBuilder::new(&mut ctx.func, &mut fb);
    let mut values = vec![None; ir.count];
    let blocks: Vec<_> = ir
        .blocks
        .iter()
        .map(|block| {
            let bb = b.create_block();
            for &V(id, t) in &block.args {
                values[id] = Some(b.append_block_param(bb, ty(t)));
            }
            bb
        })
        .collect();
    let mut callback = Signature::new(cc);
    callback.params.push(AbiParam::new(I64));
    callback.returns.push(AbiParam::new(I64));
    let sig = b.import_signature(callback);
    for (id, block) in ir.blocks.iter().enumerate() {
        b.switch_to_block(blocks[id]);
        let mut flag = None;
        for (i, &(V(dest, t), op)) in block.ops.iter().enumerate() {
            let v = |x: V| values[x.0].unwrap();
            let value = match op {
                Op::Int(x) => b.ins().iconst(I64, x),
                Op::Real(x) => b.ins().f64const(x),
                Op::Math(m, x, y) => {
                    let (x, y) = (v(x), v(y));
                    if t == Ty::F {
                        match m {
                            Math::Add => b.ins().fadd(x, y),
                            Math::Sub => b.ins().fsub(x, y),
                            Math::Mul => b.ins().fmul(x, y),
                        }
                    } else if matches!(block.ops.get(i + 1), Some((_, Op::Overflow(_)))) {
                        let (z, fail) = match m {
                            Math::Add => b.ins().sadd_overflow(x, y),
                            Math::Sub => b.ins().ssub_overflow(x, y),
                            Math::Mul => b.ins().smul_overflow(x, y),
                        };
                        flag = Some(fail);
                        z
                    } else {
                        match m {
                            Math::Add => b.ins().iadd(x, y),
                            Math::Sub => b.ins().isub(x, y),
                            Math::Mul => b.ins().imul(x, y),
                        }
                    }
                }
                Op::Overflow(_) => flag.take().unwrap(),
                Op::NonFinite(x) => {
                    let bits = b.ins().bitcast(I64, MemFlags::new(), v(x));
                    let mask = b.ins().iconst(I64, 0x7ff0000000000000);
                    let exp = b.ins().band(bits, mask);
                    b.ins().icmp(IntCC::Equal, exp, mask)
                }
                Op::Compare(c, x, y) => b.ins().icmp(
                    match c {
                        Cmp::Eq => IntCC::Equal,
                        Cmp::Ne => IntCC::NotEqual,
                        Cmp::Lt => IntCC::SignedLessThan,
                        Cmp::Le => IntCC::SignedLessThanOrEqual,
                        Cmp::Gt => IntCC::SignedGreaterThan,
                        Cmp::Ge => IntCC::SignedGreaterThanOrEqual,
                    },
                    v(x),
                    v(y),
                ),
                Op::Select(c, x, y) => b.ins().select(v(c), v(x), v(y)),
                Op::Load(p, k) | Op::Store(p, k, _) => {
                    let offset = b.ins().ishl_imm(v(k), 3);
                    let ptr = b.ins().iadd(v(p), offset);
                    if let Op::Store(_, _, x) = op {
                        b.ins().store(MemFlags::new(), v(x), ptr, 0);
                        continue;
                    }
                    b.ins().load(ty(t), MemFlags::new(), ptr, 0)
                }
                Op::RuneCount(f, p) => {
                    let call = b.ins().call_indirect(sig, v(f), &[v(p)]);
                    b.inst_results(call)[0]
                }
            };
            values[dest] = Some(value);
        }
        let args = |e: &Edge| {
            e.1.iter()
                .map(|v| values[v.0].unwrap().into())
                .collect::<Vec<BlockArg>>()
        };
        match block.end.as_ref().unwrap() {
            End::Jump(a) => b.ins().jump(blocks[a.0], &args(a)),
            End::Branch(x, a, c) => b.ins().brif(
                values[x.0].unwrap(),
                blocks[a.0],
                &args(a),
                blocks[c.0],
                &args(c),
            ),
            End::Return(x) => b.ins().return_(&[values[x.0].unwrap()]),
        };
    }
    b.seal_all_blocks();
    b.finalize();
    let text = ctx.func.display().to_string();
    let code = ctx
        .compile(&*isa, &mut Default::default())
        .map_err(|e| format!("{e:?}"))?;
    if !code.buffer.relocs().is_empty() {
        return Err("unexpected Cranelift relocation".into());
    }
    Ok((code.code_buffer().to_vec(), text))
}
