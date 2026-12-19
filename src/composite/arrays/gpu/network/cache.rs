//! Incremental evaluation for a causally closed prefix. Reuse each slot's
//! storage, including K (transposed columns) and V (rows), across appends.
use super::*;

#[derive(Clone, Copy, PartialEq)]
enum Axis {
    Fixed,
    Row,
    Column,
    Scores,
    Masked,
}

// Require every dependency to preserve the prefix. In particular, a
// reduction over token positions is safe only with a causal left operand.
fn axes(p: &Plan, logits: usize) -> Option<(usize, Vec<Axis>)> {
    use Axis::*;
    let mut token = None;
    let mut axes = vec![Fixed; p.inputs.len()];
    for id in p.inputs.len()..=logits {
        let s = &p.steps[id - 1];
        let x = axes[s.src];
        let axis = match s.op {
            Literal(_) => Fixed,
            Embedding(i) if s.src < p.inputs.len() => {
                if token.replace(i).is_some_and(|old| old != i) {
                    return None;
                }
                Row
            }
            Matmul(b) => match (x, axes[b]) {
                (Row, Fixed) => Row,
                (Row, Column) => Scores,
                (Masked, Row) => Row,
                _ => return None,
            },
            Swap(..) if x == Row => Column,
            Causal if x == Scores => Masked,
            Normalize(1, _) | Unary(_) if x == Row => Row,
            Binary(_, b) => match (x, axes[b]) {
                (Row, Fixed | Row) | (Fixed, Row) => Row,
                (Scores, Fixed) | (Fixed, Scores) => Scores,
                _ => return None,
            },
            _ => return None,
        };
        axes.push(axis)
    }
    let token = token?;
    if axes[logits] != Row
        || p.steps[..logits]
            .iter()
            .any(|s| s.rule().sources(s.src).contains(&Some(token)))
    {
        return None;
    }
    Some((token, axes))
}

pub(super) fn emit(
    p: &Plan,
    groups: &[Vec<usize>],
    logits: usize,
    code: &mut String,
    schedule: &mut Schedule,
) {
    let Some((tokens, axes)) = axes(p, logits) else {
        return;
    };
    let count = schedule.prediction_passes;
    if count == 0 || groups[count - 1].last() != Some(&logits) {
        return;
    }
    // Fused maps must agree on whether columns past the prefix are valid.
    if groups[..count]
        .iter()
        .any(|g| g.iter().any(|&j| axes[j] != axes[g[0]]))
    {
        return;
    }
    schedule.cache = Some(tokens);
    for (index, group) in groups[..count].iter().enumerate() {
        let id = group[0];
        let s = &p.steps[id - 1];
        let name = &schedule.passes[index].0;
        *code += &entry(
            &format!("append_{name}"),
            "f32",
            (p.steps.len() + 8).max(32),
        );
        code.push_str(
            " .reg .u32 position;\n setp.ge.u32 p,i,n;\n @p ret;\n ld.global.u32 position,[z];\n",
        );
        if axes[id] == Axis::Column {
            schedule.columns.push(index);
            writeln!(
                code,
                " ld.global.u32 t,[info+{}];\n mad.lo.u32 i,i,t,position;",
                32 * id + 24
            )
            .unwrap();
        } else {
            if axes[id] == Axis::Scores {
                code.push_str(" setp.gt.u32 p,i,position;\n @p ret;\n");
            }
            code.push_str(" mad.lo.u32 i,position,n,i;\n");
        }
        let mut body = Body {
            ty: "f32",
            size: 4,
            code: String::new(),
        };
        match s.op {
            Matmul(b) => row_product(&mut body, s.src, b, id, axes[s.src] == Axis::Masked),
            Binary(..) | Unary(_) => {
                for &j in group {
                    map(p, &mut body, j, Some(id), &[])
                }
            }
            _ => sequence::emit(&mut body, s, id, false, false),
        }
        *code += &body
            .code
            .replace("$float", "f32")
            .replace("$stride", "4")
            .replace("$zero", "0f00000000");
        code.push_str(" ret;\n}\n");
    }
}

// A single query has too few threads to hide serial global loads. Issue
// sixteen pairs together, preserving accumulation order and the short tail.
fn row_product(body: &mut Body, a: usize, b: usize, id: usize, prefix: bool) {
    writeln!(
        body,
        " ld.global.u64 x,[info+{}];
 ld.global.u64 z,[info+{}];
 ld.global.u32 k,[info+{}];
 mul.lo.u32 a,position,k;
 rem.u32 b,i,n;
 mov.f32 tmp,0f00000000;",
        address(a, false),
        address(b, false),
        32 * a + 24
    )
    .unwrap();
    if prefix {
        body.push_str(" add.u32 k,position,1;\n");
    }
    body.push_str("CHUNK:\n setp.lt.u32 p,k,16;\n @p bra TAIL;\n");
    for j in 0..16 {
        writeln!(
            body,
            " add.u32 t,a,{j};
 mul.wide.u32 ptr,t,4;
 add.u64 ptr,x,ptr;
 ld.global.f32 v{j},[ptr];
 mad.lo.u32 t,n,{j},b;
 mul.wide.u32 ptr,t,4;
 add.u64 ptr,z,ptr;
 ld.global.f32 v{},[ptr];",
            16 + j
        )
        .unwrap();
    }
    for j in 0..16 {
        writeln!(
            body,
            " mul.rn.f32 val,v{j},v{};\n add.rn.f32 tmp,tmp,val;",
            16 + j
        )
        .unwrap();
    }
    body.push_str(
        " add.u32 a,a,16;
 mad.lo.u32 b,n,16,b;
 sub.u32 k,k,16;
 bra CHUNK;
TAIL:
 setp.eq.u32 p,k,0;
 @p bra DONE;
 mul.wide.u32 ptr,a,4;
 add.u64 ptr,x,ptr;
 ld.global.f32 v0,[ptr];
 mul.wide.u32 ptr,b,4;
 add.u64 ptr,z,ptr;
 ld.global.f32 v1,[ptr];
 mul.rn.f32 val,v0,v1;
 add.rn.f32 tmp,tmp,val;
 add.u32 a,a,1;
 add.u32 b,b,n;
 sub.u32 k,k,1;
 bra TAIL;
DONE:\n",
    );
    write(body, id, false, "tmp");
}
