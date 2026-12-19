//! Optional Ampere TF32 MMA. Each warp owns a complete 16x8 output tile.
//! The driver checks divisibility before dispatch; no lane may exit early
//! inside a warp. Inputs, accumulators and stored results remain F32.
use super::*;

pub(super) fn emit(code: &mut String, name: &str, a: usize, b: usize, c: usize, op: Product) {
    let (lhs, rhs, dst, inner) = match op {
        Product::Forward => (address(a, false), address(b, false), c, 32 * a + 24),
        Product::Left => (address(c, true), address(b, false), a, 32 * b + 24),
        Product::Right => (address(a, false), address(c, true), b, 32 * a + 16),
    };
    *code += &entry(&format!("mma_{name}"), "f32", 8);
    writeln!(
        code,
        " .reg .b32 r<6>, height, group, sublane;
 ld.global.u64 x,[info+{lhs}];
 ld.global.u64 z,[info+{rhs}];
 ld.global.u32 height,[info+{}];
 ld.global.u32 width,[info+{}];
 ld.global.u32 k,[info+{inner}];
 shr.u32 t,i,5;
 shr.u32 h,n,7;
 setp.ge.u32 p,t,h;
 @p ret;
 shr.u32 h,width,3;
 div.u32 row,t,h;
 rem.u32 col,t,h;
 shr.u32 group,lane,2;
 and.b32 group,group,7;
 and.b32 sublane,lane,3;
 mad.lo.u32 row,row,16,group;
 mul.lo.u32 col,col,8;
 add.u32 b,col,group;
 mov.f32 v0,0f00000000;
 mov.f32 v1,0f00000000;
 mov.f32 v2,0f00000000;
 mov.f32 v3,0f00000000;
 mov.u32 j,sublane;
KLOOP:",
        32 * dst + 16,
        32 * dst + 24
    )
    .unwrap();
    // A fragments: (group + 0/8, sublane + 0/4).
    // B fragments: (sublane + 0/4, group).
    for r in 0..6 {
        let left = r < 4;
        let transpose = if left {
            matches!(op, Product::Right)
        } else {
            matches!(op, Product::Left)
        };
        let outer = if left { "row" } else { "b" };
        let stride = if left { "height" } else { "width" };
        let base = if left { "x" } else { "z" };
        writeln!(
            code,
            " add.u32 t,{outer},{};\n add.u32 h,j,{};",
            if left && r % 2 == 1 { 8 } else { 0 },
            if matches!(r, 2 | 3 | 5) { 4 } else { 0 }
        )
        .unwrap();
        if left != transpose {
            code.push_str(" mad.lo.u32 a,t,k,h;\n");
        } else {
            writeln!(code, " mad.lo.u32 a,h,{stride},t;").unwrap();
        }
        writeln!(
            code,
            " mul.wide.u32 ptr,a,4;
 add.u64 ptr,{base},ptr;
 ld.global.f32 tmp,[ptr];
 cvt.rna.tf32.f32 r{r},tmp;"
        )
        .unwrap();
    }
    code.push_str(" mma.sync.aligned.m16n8k8.row.col.f32.tf32.tf32.f32 {v0,v1,v2,v3},{r0,r1,r2,r3},{r4,r5},{v0,v1,v2,v3};
 add.u32 j,j,8;
 setp.lt.u32 p,j,k;
 @p bra KLOOP;
 mad.lo.u32 col,sublane,2,col;
 mad.lo.u32 i,row,width,col;\n");
    writeln!(
        code,
        " ld.global.u64 x,[info+{}];",
        address(dst, !matches!(op, Product::Forward))
    )
    .unwrap();
    for r in 0..4 {
        if r == 2 {
            code.push_str(" mad.lo.u32 i,width,8,i;\n");
        }
        writeln!(code, " add.u32 t,i,{};", r % 2).unwrap();
        let reg = format!("v{r}");
        if !matches!(op, Product::Forward) {
            load(code, "f32", 4, "acc", "t");
            writeln!(code, " add.rn.f32 {reg},acc,{reg};").unwrap();
        }
        check(code, "f32", &reg);
        store(code, "f32", 4, &reg, "x", "t");
    }
    code.push_str(" ret;\n}\n");
}
