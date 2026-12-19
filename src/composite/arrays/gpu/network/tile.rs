//! Cooperative 16x16 output tiles. The two 16x17 shared panels are
//! populated in physical row-major order, including for the two pullbacks.
use super::*;

pub(super) fn emit(
    code: &mut String,
    name: &str,
    a: usize,
    b: usize,
    c: usize,
    op: Product,
) -> (usize, usize) {
    let (lhs, rhs, dst, inner, axis) = match op {
        Product::Forward => (address(a, false), address(b, false), c, a, 1),
        Product::Left => (address(c, true), address(b, false), a, b, 1),
        Product::Right => (address(a, false), address(c, true), b, a, 0),
    };
    *code += &entry(&format!("tile_{name}"), "f32", 36);
    writeln!(
        code,
        " .shared .align 16 .b8 panel[2176];
 .reg .u32 height, tx, ty, bx, by, sa, sb, la, lb, enter, leave;
 .reg .pred valid, inside;
 ld.global.u64 x,[info+{lhs}];
 ld.global.u64 z,[info+{rhs}];
 ld.global.u32 height,[info+{}];
 ld.global.u32 width,[info+{}];
 ld.global.u32 k,[info+{}];
 shr.u32 ty,lane,4;
 and.b32 tx,lane,15;
 add.u32 t,width,15;
 shr.u32 t,t,4;
 div.u32 by,block,t;
 rem.u32 bx,block,t;
 shl.b32 bx,bx,4;
 shl.b32 by,by,4;
 add.u32 row,by,ty;
 add.u32 col,bx,tx;
 mov.u32 sa,panel;
 add.u32 sb,sa,1088;
 mad.lo.u32 la,ty,68,sa;
 mad.lo.u32 lb,tx,4,sb;
 mad.lo.u32 t,ty,17,tx;
 mad.lo.u32 u,tx,17,ty;
 mad.lo.u32 sa,{},4,sa;
 mad.lo.u32 sb,{},4,sb;
 mov.f32 tmp,0f00000000;
 mov.u32 j,0;
PANEL:
 setp.ge.u32 p,j,k;
 @p bra FINISH;
 add.u32 enter,j,tx;
 add.u32 leave,j,ty;
 mov.f32 v0,0f00000000;
 mov.f32 v1,0f00000000;",
        32 * dst + 16,
        32 * dst + 24,
        32 * inner + 16 + axis * 8,
        if matches!(op, Product::Right) {
            "u"
        } else {
            "t"
        },
        if matches!(op, Product::Left) {
            "u"
        } else {
            "t"
        }
    )
    .unwrap();
    if matches!(op, Product::Right) {
        code.push_str(" add.u32 a,by,tx;\n setp.lt.u32 valid,a,height;\n setp.lt.u32 inside,leave,k;\n mad.lo.u32 a,leave,height,a;\n");
    } else {
        code.push_str(" setp.lt.u32 valid,row,height;\n setp.lt.u32 inside,enter,k;\n mad.lo.u32 a,row,k,enter;\n");
    }
    code.push_str(" and.pred valid,valid,inside;\n mul.wide.u32 ptr,a,4;\n add.u64 ptr,x,ptr;\n @valid ld.global.f32 v0,[ptr];\n");
    if matches!(op, Product::Left) {
        code.push_str(" add.u32 b,bx,ty;\n setp.lt.u32 valid,b,width;\n setp.lt.u32 inside,enter,k;\n mad.lo.u32 b,b,k,enter;\n");
    } else {
        code.push_str(" setp.lt.u32 valid,col,width;\n setp.lt.u32 inside,leave,k;\n mad.lo.u32 b,leave,width,col;\n");
    }
    code.push_str(
        " and.pred valid,valid,inside;
 mul.wide.u32 ptr,b,4;
 add.u64 ptr,z,ptr;
 @valid ld.global.f32 v1,[ptr];
 st.shared.f32 [sa],v0;
 st.shared.f32 [sb],v1;
 bar.sync 0;\n",
    );
    for d in 0..16 {
        writeln!(
            code,
            " ld.shared.f32 v{},[la+{}];\n ld.shared.f32 v{},[lb+{}];",
            2 * d + 2,
            d * 4,
            2 * d + 3,
            d * 68
        )
        .unwrap();
    }
    for d in 0..16 {
        writeln!(
            code,
            " mul.rn.f32 val,v{},v{};\n add.rn.f32 tmp,tmp,val;",
            2 * d + 2,
            2 * d + 3
        )
        .unwrap();
    }
    writeln!(
        code,
        " bar.sync 0;
 add.u32 j,j,16;
 bra PANEL;
FINISH:
 setp.ge.u32 p,row,height;
 @p ret;
 setp.ge.u32 p,col,width;
 @p ret;
 mad.lo.u32 i,row,width,col;
 ld.global.u64 x,[info+{}];",
        address(dst, !matches!(op, Product::Forward))
    )
    .unwrap();
    if !matches!(op, Product::Forward) {
        load(code, "f32", 4, "acc", "i");
        code.push_str(" add.rn.f32 tmp,acc,tmp;\n");
    }
    check(code, "f32", "tmp");
    store(code, "f32", 4, "tmp", "x", "i");
    code.push_str(" ret;\n}\n");
    (inner, axis)
}
