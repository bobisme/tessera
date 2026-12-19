//! Each lane owns its output. Embedding pullbacks scan token positions in
//! order, so repeated IDs need no floating-point atomics.
use super::*;

fn base(code: &mut String, reg: &str, id: usize, adj: bool) {
    writeln!(code, " ld.global.u64 {reg},[info+{}];", address(id, adj)).unwrap()
}
fn extent(code: &mut String, reg: &str, id: usize, axis: usize) {
    writeln!(
        code,
        " ld.global.u32 {reg},[info+{}];",
        32 * id + 16 + 8 * axis
    )
    .unwrap()
}
fn fetch(code: &mut String, base: &str, index: &str, reg: &str) {
    writeln!(
        code,
        " mul.wide.u32 ptr,{index},4;\n add.u64 ptr,{base},ptr;\n ld.global.f32 {reg},[ptr];"
    )
    .unwrap()
}
pub(super) fn emit(code: &mut Body, s: &Step, id: usize, back: bool, batched: bool) {
    let a = s.src;
    extent(code, "width", a, 1);
    match s.op {
        Reshape(_) => read(code, if back { id } else { a }, back, "tmp"),
        Swap(..) => {
            let (src, dst) = if back { (id, a) } else { (a, id) };
            extent(code, "width", dst, 1);
            extent(code, "h", dst, 0);
            code.push_str(
                " div.u32 row,i,width;\n rem.u32 col,i,width;\n mad.lo.u32 j,col,h,row;\n",
            );
            base(code, "x", src, back);
            if batched {
                code.push_str(" div.u32 t,row,h;\n rem.u32 row,row,h;\n mad.lo.u32 j,col,h,row;\n mul.lo.u32 t,t,h;\n mad.lo.u32 j,t,width,j;\n");
            }
            load(&mut code.code, code.ty, code.size, "tmp", "j");
        }
        Embedding(ids) => {
            base(code, "x", ids, false);
            code.push_str(" div.u32 row,i,width;\n rem.u32 col,i,width;\n");
            if back {
                extent(code, "h", ids, 0);
                base(code, "y", id, true);
                read(code, a, true, "acc");
                base(code, "x", ids, false);
                code.push_str(" mov.u32 j,0;\nTOKENS:\n setp.ge.u32 p,j,h;\n @p bra END;\n");
                fetch(code, "x", "j", "v0");
                code.push_str(" cvt.rzi.u32.f32 b,v0;\n setp.ne.u32 p,b,row;\n @p bra NEXT;\n mad.lo.u32 t,j,width,col;\n");
                fetch(code, "y", "t", "tmp");
                code.push_str(
                    " add.rn.f32 acc,acc,tmp;\nNEXT:\n add.u32 j,j,1;\n bra TOKENS;\nEND:\n",
                );
                write(code, a, true, "acc");
                return;
            }
            fetch(code, "x", "row", "v0");
            code.push_str(" cvt.rzi.u32.f32 b,v0;\n mad.lo.u32 t,b,width,col;\n");
            base(code, "x", a, false);
            fetch(code, "x", "t", "tmp");
        }
        Normalize(1, true) => layer(code, a, id, back),
        Causal | Normalize(1, false) | CrossEntropy(_) => {
            let softmax = !matches!(s.op, CrossEntropy(_));
            if softmax || back {
                code.push_str(" div.u32 row,i,width;\n rem.u32 col,i,width;\n")
            } else {
                code.push_str(" mov.u32 row,i;\n")
            }
            code.push_str(" mul.lo.u32 a,row,width;\n");
            if let CrossEntropy(labels) = s.op {
                base(code, "z", labels, false);
                fetch(code, "z", "row", "v0");
                code.push_str(" cvt.rzi.u32.f32 b,v0;\n mov.u32 h,width;\n");
            } else if matches!(s.op, Normalize(..)) {
                code.push_str(" mov.u32 h,width;\n")
            } else {
                if batched {
                    code.push_str(" rem.u32 row,row,width;\n");
                }
                code.push_str(" add.u32 h,row,1;\n setp.gt.u32 p,col,row;\n");
                if back {
                    code.push_str(" @p ret;\n")
                } else {
                    code.push_str(" mov.f32 tmp,0f00000000;\n @p bra END;\n")
                }
            }
            if softmax && back {
                // p_j (g_j - dot(p,g)), restricted to the visible prefix.
                base(code, "x", id, false);
                base(code, "y", id, true);
                code.push_str(" mov.f32 acc,0f00000000;\n mov.u32 j,0;\nDOT:\n add.u32 t,a,j;\n");
                fetch(code, "x", "t", "v0");
                fetch(code, "y", "t", "v1");
                code.push_str(" mul.rn.f32 tmp,v0,v1;\n add.rn.f32 acc,acc,tmp;\n add.u32 j,j,1;\n setp.lt.u32 p,j,h;\n @p bra DOT;\n");
                fetch(code, "x", "i", "v0");
                fetch(code, "y", "i", "v1");
                code.push_str(" sub.rn.f32 tmp,v1,acc;\n mul.rn.f32 tmp,tmp,v0;\n");
            } else {
                base(code, "x", a, false);
                fetch(code, "x", "a", "v2");
                code.push_str(" mov.u32 j,0;\nMAXIMUM:\n add.u32 t,a,j;\n");
                fetch(code, "x", "t", "v0");
                code.push_str(" max.f32 v2,v2,v0;\n add.u32 j,j,1;\n setp.lt.u32 p,j,h;\n @p bra MAXIMUM;\n mov.u32 j,0;\n mov.f32 acc,0f00000000;\nDENOM:\n add.u32 t,a,j;\n");
                fetch(code, "x", "t", "v0");
                writeln!(
                    code,
                    " sub.rn.f32 v0,v0,v2;\n mul.rn.f32 v0,v0,{};\n ex2.approx.f32 v0,v0;",
                    number(std::f64::consts::LOG2_E, true)
                )
                .unwrap();
                if softmax || back {
                    code.push_str(" setp.eq.u32 p,j,col;\n @p mov.f32 val,v0;\n")
                }
                code.push_str(" add.rn.f32 acc,acc,v0;\n add.u32 j,j,1;\n setp.lt.u32 p,j,h;\n @p bra DENOM;\n");
                if softmax || back {
                    code.push_str(" div.rn.f32 tmp,val,acc;\n");
                    if back {
                        base(code, "y", id, true);
                        fetch(code, "y", "row", "v1");
                        code.push_str(" setp.eq.u32 p,col,b;\n @p sub.rn.f32 tmp,tmp,0f3F800000;\n mul.rn.f32 tmp,tmp,v1;\n");
                    } else {
                        code.push_str("END:\n")
                    }
                } else {
                    // (max - correct logit) + ln(sum(exp(logit - max))).
                    code.push_str(" add.u32 t,a,b;\n");
                    fetch(code, "x", "t", "v1");
                    writeln!(code," sub.rn.f32 tmp,v2,v1;\n lg2.approx.f32 acc,acc;\n mul.rn.f32 acc,acc,{};\n add.rn.f32 tmp,tmp,acc;",number(std::f64::consts::LN_2,true)).unwrap();
                }
            }
        }
        _ => unreachable!(),
    }
    if back {
        accumulate(code, a)
    } else {
        write(code, id, false, "tmp")
    }
}

// One block per query. Retain P for the pullback and feed the value
// contraction directly from shared memory, in the same reduction order.
pub(super) fn fuse(code: &mut String, s: &Step, prob: usize, value: usize, dst: usize) {
    *code += &entry(&format!("attention_{dst}"), "f32", 8);
    code.push_str(" .shared .align 4 .b8 probs[1024];\n");
    extent(code, "width", prob, 1);
    code.push_str(
        " setp.ge.u32 p,lane,width;
 @p bra JOIN;
 mad.lo.u32 i,block,width,lane;\n",
    );
    let mut body = Body {
        code: String::new(),
        ty: "f32",
        size: 4,
    };
    emit(&mut body, s, prob, false, true);
    *code += &body.code;
    code.push_str(
        " mov.u32 t,probs;
 mad.lo.u32 t,lane,4,t;
 st.shared.f32 [t],tmp;
JOIN:
 bar.sync 0;\n",
    );
    extent(code, "h", value, 1);
    base(code, "y", value, false);
    code.push_str(
        " setp.ge.u32 p,lane,h;
 @p ret;
 div.u32 a,block,width;
 mul.lo.u32 a,a,width;
 mad.lo.u32 a,a,h,lane;
 mov.u32 t,probs;
 mov.f32 tmp,0f00000000;
 mov.u32 j,0;
VALUE:
 ld.shared.f32 v0,[t];\n",
    );
    fetch(code, "y", "a", "v1");
    code.push_str(
        " mul.rn.f32 val,v0,v1;
 add.rn.f32 tmp,tmp,val;
 add.u32 t,t,4;
 add.u32 a,a,h;
 add.u32 j,j,1;
 setp.lt.u32 p,j,width;
 @p bra VALUE;
 mad.lo.u32 i,block,h,lane;\n",
    );
    check(code, "f32", "tmp");
    base(code, "x", dst, false);
    store(code, "f32", 4, "tmp", "x", "i");
    code.push_str(" ret;\n}\n");
}

// One lane per element, in logical row order for both moment sums.
fn layer(code: &mut Body, a: usize, id: usize, back: bool) {
    base(code, "x", a, false);
    code.push_str(
        " div.u32 row,i,width;
 mul.lo.u32 a,row,width;
 cvt.rn.f32.u32 v1,width;
 mov.f32 v2,0f00000000;
 mov.u32 j,0;\n",
    );
    fetch(code, "x", "a", "v0");
    code.push_str("MEAN:\n add.u32 t,a,j;\n");
    fetch(code, "x", "t", "tmp");
    code.push_str(
        " sub.rn.f32 tmp,tmp,v0;
 add.rn.f32 v2,v2,tmp;
 add.u32 j,j,1;
 setp.lt.u32 p,j,width;
 @p bra MEAN;
 div.rn.f32 v2,v2,v1;
 mov.f32 acc,0f00000000;
 mov.u32 j,0;\n",
    );
    if back {
        base(code, "y", id, false);
        base(code, "z", id, true);
        code.push_str(" mov.f32 v3,0f00000000;\n mov.f32 v4,0f00000000;\n");
    }
    code.push_str("VARIANCE:\n add.u32 t,a,j;\n");
    fetch(code, "x", "t", "tmp");
    code.push_str(" sub.rn.f32 tmp,tmp,v0;\n sub.rn.f32 tmp,tmp,v2;\n mul.rn.f32 tmp,tmp,tmp;\n add.rn.f32 acc,acc,tmp;\n");
    if back {
        fetch(code, "y", "t", "val");
        fetch(code, "z", "t", "tmp");
        code.push_str(" add.rn.f32 v3,v3,tmp;\n mul.rn.f32 tmp,tmp,val;\n add.rn.f32 v4,v4,tmp;\n");
    }
    code.push_str(" add.u32 j,j,1;\n setp.lt.u32 p,j,width;\n @p bra VARIANCE;\n");
    check(code, "f32", "acc");
    writeln!(code," div.rn.f32 acc,acc,v1;\n add.rn.f32 acc,acc,{};\n sqrt.rn.f32 acc,acc;\n div.rn.f32 acc,0f3F800000,acc;",number(1e-5,true)).unwrap();
    if back {
        fetch(code, "y", "i", "val");
        fetch(code, "z", "i", "tmp");
        code.push_str(" div.rn.f32 v3,v3,v1;\n div.rn.f32 v4,v4,v1;\n mul.rn.f32 val,val,v4;\n sub.rn.f32 tmp,tmp,v3;\n sub.rn.f32 tmp,tmp,val;\n");
    } else {
        fetch(code, "x", "i", "tmp");
        code.push_str(" sub.rn.f32 tmp,tmp,v0;\n sub.rn.f32 tmp,tmp,v2;\n");
    }
    code.push_str(" mul.rn.f32 tmp,tmp,acc;\n");
}
pub(super) fn updates(code: &mut String) {
    for adam in [false, true] {
        *code += &entry(if adam { "adamw" } else { "sgd" }, "f32", 8);
        code.push_str(" setp.ge.u32 p,i,n;\n @p ret;\n mov.b64 {a,b},z;\n mov.b32 v0,a;\n");
        fetch(code, "x", "i", "val");
        fetch(code, "y", "i", "tmp");
        if adam {
            // Interleaved first/second moments. Correction factors are
            // rounded once on the host and shared by all parameter lanes.
            let f = |x| number(x, true);
            writeln!(
                code,
                " mul.wide.u32 ptr,i,8;
 add.u64 ptr,info,ptr;
 ld.global.f32 v1,[ptr];
 ld.global.f32 v2,[ptr+4];
 mul.rn.f32 v1,v1,{};
 mul.rn.f32 v3,tmp,{};
 add.rn.f32 v1,v1,v3;
 mul.rn.f32 v2,v2,{};
 mul.rn.f32 v3,tmp,tmp;
 mul.rn.f32 v3,v3,{};
 add.rn.f32 v2,v2,v3;
 st.global.f32 [ptr],v1;
 st.global.f32 [ptr+4],v2;",
                f(0.9),
                f(0.1),
                f(0.999),
                f(0.001)
            )
            .unwrap();
            check(code, "f32", "v1");
            check(code, "f32", "v2");
            code.push_str(" ld.param.u64 z,[correction];\n mov.b64 {v3,v4},z;\n div.rn.f32 v1,v1,v3;\n div.rn.f32 v2,v2,v4;\n");
            writeln!(code," sqrt.rn.f32 v2,v2;\n add.rn.f32 v2,v2,{};\n div.rn.f32 tmp,v1,v2;\n mul.rn.f32 v3,val,{};\n add.rn.f32 tmp,tmp,v3;",f(1e-8),f(0.01)).unwrap();
        }
        code.push_str(" mul.rn.f32 tmp,tmp,v0;\n sub.rn.f32 val,val,tmp;\n");
        check(code, "f32", "val");
        store(code, "f32", 4, "val", "x", "i");
        code.push_str(" ret;\n}\n");
    }
}
