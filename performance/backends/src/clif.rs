use super::Loop;
use cranelift::{native, prelude::*};
use types::{F64, I8, I32, I64};

pub fn emit(plan: Loop) -> Vec<u8> {
    let mut flags = settings::builder();
    flags.set("opt_level", "speed").unwrap();
    let isa = native::builder()
        .unwrap()
        .finish(settings::Flags::new(flags))
        .unwrap();
    let mut ctx = codegen::Context::new();
    ctx.func.signature.call_conv = isa.default_call_conv();
    ctx.func.signature.params.extend([AbiParam::new(I64); 3]);
    ctx.func.signature.returns.push(AbiParam::new(I32));
    let mut fb = FunctionBuilderContext::new();
    let mut b = FunctionBuilder::new(&mut ctx.func, &mut fb);
    let entry = b.create_block();
    let head = b.create_block();
    let body = b.create_block();
    let done = b.create_block();
    let overflow = b.create_block();
    b.append_block_params_for_function_params(entry);
    b.switch_to_block(entry);
    let [ptr, n, out] = *b.block_params(entry) else {
        unreachable!()
    };
    let zero = b.ins().iconst(I64, 0);
    let init = if plan == Loop::Energy {
        b.ins().f64const(0.0)
    } else {
        zero
    };
    let acc_ty = if plan == Loop::Energy { F64 } else { I64 };
    for ty in [I64, I64, acc_ty, I64] {
        b.append_block_param(head, ty);
    }
    b.ins()
        .jump(head, &[ptr.into(), n.into(), init.into(), zero.into()]);
    b.switch_to_block(head);
    let [p, left, acc, inside] = *b.block_params(head) else {
        unreachable!()
    };
    b.ins().brif(left, body, &[], done, &[]);
    b.switch_to_block(body);
    let mem = MemFlags::new();
    let (next, state) = match plan {
        Loop::Energy => {
            let x = b.ins().load(F64, mem, p, 0);
            let y = b.ins().fmul(x, x);
            (b.ins().fadd(acc, y), inside)
        }
        Loop::Fields => {
            let x = b.ins().load(I8, mem, p, 0);
            let comma = b.ins().icmp_imm(IntCC::Equal, x, 44);
            let space = b.ins().icmp_imm(IntCC::Equal, x, 32);
            let one = b.ins().iconst(I64, 1);
            let state = b.ins().select(space, inside, one);
            let state = b.ins().select(comma, zero, state);
            let start = b.ins().band_not(state, inside);
            (b.ins().iadd(acc, start), state)
        }
        Loop::Sum | Loop::Squares => {
            let x = b.ins().load(I64, mem, p, 0);
            let x = if plan == Loop::Squares {
                let (y, fail) = b.ins().smul_overflow(x, x);
                let add = b.create_block();
                b.ins().brif(fail, overflow, &[], add, &[]);
                b.switch_to_block(add);
                y
            } else {
                x
            };
            let (sum, fail) = b.ins().sadd_overflow(acc, x);
            let advance = b.create_block();
            b.ins().brif(fail, overflow, &[], advance, &[]);
            b.switch_to_block(advance);
            (sum, inside)
        }
    };
    let p = b
        .ins()
        .iadd_imm(p, if plan == Loop::Fields { 1 } else { 8 });
    let left = b.ins().iadd_imm(left, -1);
    b.ins()
        .jump(head, &[p.into(), left.into(), next.into(), state.into()]);
    b.switch_to_block(done);
    b.ins().store(mem, acc, out, 0);
    let ok = b.ins().iconst(I32, 0);
    b.ins().return_(&[ok]);
    if matches!(plan, Loop::Sum | Loop::Squares) {
        b.switch_to_block(overflow);
        let fail = b.ins().iconst(I32, 1);
        b.ins().return_(&[fail]);
    }
    b.seal_all_blocks();
    b.finalize();
    let result = ctx.compile(&*isa, &mut Default::default()).unwrap();
    assert!(result.buffer.relocs().is_empty());
    result.code_buffer().to_vec()
}
