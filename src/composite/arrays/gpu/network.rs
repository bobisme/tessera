//! Dense reverse mode. One launch per matrix product or contiguous group
//! of equal-shape maps. Each thread owns one destination, including in AD.
use super::*;
mod cache;
mod mma;
mod sequence;
mod tile;

#[derive(Default)]
pub(super) struct Schedule {
    pub targets: Vec<(String, usize)>,
    pub shapes: Vec<Shape>,
    pub passes: Vec<(String, usize)>,
    pub token_axes: Vec<(usize, usize, usize)>,
    pub logits: Option<usize>,
    pub prediction_passes: usize,
    pub nonempty: Vec<usize>,
    pub tiles: Vec<(usize, usize, usize)>,
    pub cache: Option<usize>,
    pub columns: Vec<usize>,
    pub reshapes: Vec<(usize, usize)>,
    pub tensor: String,
    pub fused: Vec<(usize, usize)>,
}

// Device table per slot: primal address, adjoint address, rows, columns.
fn address(id: usize, adj: bool) -> usize {
    32 * id + 8 * usize::from(adj)
}
// Template placeholders apply only to dense scalar instructions. Slot
// addresses and their byte offsets remain independent of element width.
struct Body {
    code: String,
    ty: &'static str,
    size: usize,
}
impl std::ops::Deref for Body {
    type Target = String;
    fn deref(&self) -> &String {
        &self.code
    }
}
impl std::ops::DerefMut for Body {
    fn deref_mut(&mut self) -> &mut String {
        &mut self.code
    }
}
fn read(code: &mut Body, id: usize, adj: bool, reg: &str) {
    writeln!(code, " ld.global.u64 x,[info+{}];", address(id, adj)).unwrap();
    load(&mut code.code, code.ty, code.size, reg, "i");
}
fn write(code: &mut Body, id: usize, adj: bool, reg: &str) {
    check(&mut code.code, code.ty, reg);
    writeln!(code, " ld.global.u64 x,[info+{}];", address(id, adj)).unwrap();
    store(&mut code.code, code.ty, code.size, reg, "x", "i");
}
fn accumulate(code: &mut Body, id: usize) {
    read(code, id, true, "acc");
    code.push_str(" add.rn.$float acc,acc,tmp;\n");
    write(code, id, true, "acc");
}

// C = A B; dA += dC Bᵀ; dB += Aᵀ dC. Transposition changes
// just the start and increment of each reader, with no temporary copy.
#[derive(Clone, Copy)]
enum Product {
    Forward,
    Left,
    Right,
}
fn product(code: &mut Body, a: usize, b: usize, c: usize, op: Product, batched: bool) {
    let (lhs, rhs, dst, inner) = match op {
        Product::Forward => (address(a, false), address(b, false), c, 32 * a + 24),
        Product::Left => (address(c, true), address(b, false), a, 32 * b + 24),
        Product::Right => (address(a, false), address(c, true), b, 32 * a + 16),
    };
    writeln!(
        code,
        " ld.global.u64 x,[info+{lhs}];
 ld.global.u64 z,[info+{rhs}];
 ld.global.u32 width,[info+{}];
 ld.global.u32 k,[info+{inner}];
 div.u32 row,i,width;
 rem.u32 col,i,width;",
        32 * dst + 24
    )
    .unwrap();
    if batched {
        writeln!(
            code,
            " ld.global.u32 u,[info+{}];
 div.u32 j,row,u;
 rem.u32 row,row,u;
 mul.lo.u32 j,j,k;
 mul.lo.u32 t,j,u;
 mul.lo.u32 h,j,width;
 mul.wide.u32 ptr,t,$stride;
 add.u64 x,x,ptr;
 mul.wide.u32 ptr,h,$stride;
 add.u64 z,z,ptr;",
            32 * dst + 16
        )
        .unwrap();
    }
    if matches!(op, Product::Right) {
        writeln!(
            code,
            " mov.u32 a,row;\n ld.global.u32 t,[info+{}];",
            32 * a + 24
        )
        .unwrap();
    } else {
        code.push_str(" mul.lo.u32 a,row,k;\n mov.u32 t,1;\n");
    }
    if matches!(op, Product::Left) {
        code.push_str(" mul.lo.u32 b,col,k;\n mov.u32 h,1;\n");
    } else {
        code.push_str(" mov.u32 b,col;\n mov.u32 h,width;\n");
    }
    code.push_str(
        " mov.$float tmp,$zero;
 mov.u32 j,0;
DOT:
 setp.ge.u32 p,j,k;
 @p bra DONE;
 mul.wide.u32 ptr,a,$stride;
 add.u64 ptr,x,ptr;
 ld.global.$float v0,[ptr];
 mul.wide.u32 ptr,b,$stride;
 add.u64 ptr,z,ptr;
 ld.global.$float v1,[ptr];
 mul.rn.$float val,v0,v1;
 add.rn.$float tmp,tmp,val;
 add.u32 a,a,t;
 add.u32 b,b,h;
 add.u32 j,j,1;
 bra DOT;
DONE:\n",
    );
    if matches!(op, Product::Forward) {
        write(code, dst, false, "tmp")
    } else {
        accumulate(code, dst)
    }
}

fn operand(p: &Plan, code: &mut Body, id: usize, reg: &str, local: usize) {
    if id >= local && !matches!(p.steps[id - 1].op, Literal(_)) {
        writeln!(code, " mov.$float {reg},v{};", id + 2).unwrap();
        return;
    }
    if id > 0
        && let Literal(x) = p.steps[id - 1].op
    {
        writeln!(code, " mov.$float {reg},{};", number(x, p.inputs[0].single)).unwrap();
    } else {
        read(code, id, false, reg)
    }
}

fn map(p: &Plan, code: &mut Body, id: usize, local: Option<usize>, active: &[bool]) {
    let s = &p.steps[id - 1];
    let a = s.src;
    let start = local.unwrap_or(usize::MAX);
    operand(p, code, a, "v0", start);
    if let Binary(_, b) = s.op {
        operand(p, code, b, "v1", start)
    }
    if local.is_some() {
        let inst = match s.op {
            Binary("+", _) => "add.rn.$float val,v0,v1",
            Binary("-", _) => "sub.rn.$float val,v0,v1",
            Binary("*", _) => "mul.rn.$float val,v0,v1",
            Binary("/", _) => "div.rn.$float val,v0,v1",
            Unary("abs") => "abs.$float val,v0",
            Unary("sqrt") => "sqrt.rn.$float val,v0",
            _ => unreachable!(),
        };
        writeln!(code, " {inst};").unwrap();
        // Keep internal edges in registers; save primals for the reverse pass.
        writeln!(code, " mov.$float v{},val;", id + 2).unwrap();
        write(code, id, false, "val");
        return;
    }
    read(code, id, true, "g0");
    match s.op {
        Binary(op, b) => {
            for (right, dst) in [(false, a), (true, b)] {
                if !active[dst] {
                    continue;
                }
                match (op, right) {
                    ("*", false) => code.push_str(" mul.rn.$float tmp,g0,v1;\n"),
                    ("*", true) => code.push_str(" mul.rn.$float tmp,g0,v0;\n"),
                    ("-", true) => code.push_str(" neg.$float tmp,g0;\n"),
                    ("/", false) => code.push_str(" div.rn.$float tmp,g0,v1;\n"),
                    ("/", true) => {
                        read(code, id, false, "val");
                        code.push_str(
                            " neg.$float tmp,g0;\n mul.rn.$float tmp,tmp,val;\n div.rn.$float tmp,tmp,v1;\n",
                        );
                    }
                    _ => code.push_str(" mov.$float tmp,g0;\n"),
                }
                accumulate(code, dst);
            }
        }
        Unary(op) => {
            code.push_str(" setp.eq.$float p,v0,$zero;\n @p atom.global.or.b32 u,[flag],2;\n");
            if op == "sqrt" {
                read(code, id, false, "val");
                code.push_str(" add.rn.$float tmp,val,val;\n div.rn.$float tmp,g0,tmp;\n");
            } else {
                code.push_str(
                    " setp.lt.$float p,v0,$zero;\n neg.$float tmp,g0;\n @!p mov.$float tmp,g0;\n",
                );
            }
            accumulate(code, a);
        }
        _ => unreachable!(),
    }
}

pub(super) fn compile(p: &Plan, tree: bool) -> ResultOf<Kernel> {
    let single = p.inputs[0].single;
    let (ty, size) = if single { ("f32", 4) } else { ("f64", 8) };
    let err = "GPU training requires distinct gradients of one final sum";
    let mut schedule = Schedule::default();
    let mut loss = None;
    for (field, id) in &p.outputs {
        let Some(Step {
            op: Grad(l), src, ..
        }) = id.checked_sub(1).and_then(|j| p.steps.get(j))
        else {
            return Err(err.into());
        };
        if loss.replace(*l).is_some_and(|old| old != *l)
            || schedule.targets.iter().any(|t| t.1 == *src)
        {
            return Err(err.into());
        }
        schedule.targets.push((field.clone(), *src));
    }
    let loss = loss.ok_or(err)?;
    if loss == 0
        || !matches!(p.steps[loss - 1].op, Sum)
        || p.steps[loss..]
            .iter()
            .any(|s| !matches!(s.op,Grad(l) if l==loss))
    {
        return Err(err.into());
    }
    let seed = p.steps[loss - 1].src;
    let shape = p.slots[seed].clone();
    if shape.is_empty() {
        return Err(err.into());
    }
    schedule.shapes = p.slots[..loss].to_vec();
    let mut active = vec![false; loss];
    for &(_, id) in &schedule.targets {
        active[id] = true
    }
    let mut groups: Vec<Vec<usize>> = vec![];
    for id in p.inputs.len()..loss {
        let s = &p.steps[id - 1];
        let domain = &p.slots[id];
        match s.op {
            Literal(_) => continue,
            Embedding(i) => schedule.token_axes.push((i, s.src, 0)),
            CrossEntropy(i) if tree => {
                schedule.token_axes.push((i, s.src, 1));
                if id == seed {
                    schedule.logits = Some(s.src)
                }
            }
            Causal if tree => {}
            Normalize(1, false) if single && tree => schedule.nonempty.push(s.src),
            Normalize(1, true) if single => schedule.nonempty.push(s.src),
            CrossEntropy(_) | Causal | Normalize(1, false) if single => {
                return Err("GPU exp/log approximations require --target cuda-tree".into());
            }
            Swap(0, 1) | Swap(1, 0) if domain.len() == 2 => {}
            Swap(1, 2) | Swap(2, 1) if single && domain.len() == 3 => {}
            Reshape(ref axes)
                if single && !p.slots[s.src].is_empty() && !axes.iter().any(|s| s == "_") =>
            {
                schedule.reshapes.push((s.src, id))
            }
            Matmul(_) if domain.len() == 2 || (single && domain.len() == 3) => {}
            Unary("abs" | "sqrt") | Binary("+" | "-" | "*" | "/", _) if !domain.is_empty() => {
                for arg in s.rule().sources(s.src).into_iter().flatten() {
                    if p.slots[arg] != *domain
                        && !(arg > 0 && matches!(p.steps[arg - 1].op, Literal(_)))
                    {
                        return Err(unsupported(s.line));
                    }
                }
            }
            _ => return Err(unsupported(s.line)),
        }
        active[id] = s
            .rule()
            .sources(s.src)
            .into_iter()
            .flatten()
            .any(|j| active[j]);
        if matches!(s.op, Unary(_) | Binary(..))
            && let Some(last) = groups.last_mut()
            && matches!(p.steps[last[0] - 1].op, Unary(_) | Binary(..))
            && p.slots[last[0]] == *domain
        {
            last.push(id);
        } else {
            groups.push(vec![id])
        }
    }
    let mut needed = vec![false; loss];
    needed[seed] = active[seed];
    for id in (p.inputs.len()..loss).rev() {
        if needed[id] {
            let s = &p.steps[id - 1];
            for j in s.rule().sources(s.src).into_iter().flatten() {
                needed[j] = active[j]
            }
        }
    }
    let mut code = String::from(".version 7.0\n.target sm_70\n.address_size 64\n");
    let mut pass = |name: String, domain: usize, body: &mut dyn FnMut(&mut Body)| {
        code += &entry(&name, ty, loss + 8);
        code.push_str(" setp.ge.u32 p,i,n;\n @p ret;\n");
        let mut body_code = Body {
            code: String::new(),
            ty,
            size,
        };
        body(&mut body_code);
        code += &body_code
            .code
            .replace("$float", ty)
            .replace("$stride", &size.to_string())
            .replace("$zero", &number(0., single))
            .replace("$one", &number(1., single));
        code.push_str(" ret;\n}\n");
        schedule.passes.push((name, domain));
    };
    for group in &groups {
        let id = group[0];
        let s = &p.steps[id - 1];
        if matches!(
            s.op,
            Embedding(_) | CrossEntropy(_) | Causal | Normalize(..) | Swap(..) | Reshape(_)
        ) {
            pass(format!("sequence_{id}"), id, &mut |c| {
                sequence::emit(c, s, id, false, p.slots[id].len() == 3)
            });
        } else if let Matmul(b) = s.op {
            pass(format!("product_{id}"), id, &mut |c| {
                product(c, s.src, b, id, Product::Forward, p.slots[id].len() == 3)
            });
        } else {
            pass(format!("map_{id}"), id, &mut |c| {
                for &j in group {
                    map(p, c, j, Some(id), &active)
                }
            });
        }
    }
    pass("seed".into(), seed, &mut |c| {
        c.push_str(" mov.$float val,$one;\n");
        write(c, seed, true, "val");
    });
    for group in groups.iter().rev() {
        let id = group[0];
        let s = &p.steps[id - 1];
        if matches!(
            s.op,
            Embedding(_) | CrossEntropy(_) | Causal | Normalize(..) | Swap(..) | Reshape(_)
        ) {
            if needed[id] {
                pass(format!("pull_{id}"), s.src, &mut |c| {
                    sequence::emit(c, s, id, true, p.slots[id].len() == 3)
                });
            }
        } else if let Matmul(b) = s.op {
            if needed[id] && active[s.src] {
                pass(format!("left_{id}"), s.src, &mut |c| {
                    product(c, s.src, b, id, Product::Left, p.slots[id].len() == 3)
                })
            }
            if needed[id] && active[b] {
                pass(format!("right_{id}"), b, &mut |c| {
                    product(c, s.src, b, id, Product::Right, p.slots[id].len() == 3)
                })
            }
        } else if group.iter().any(|&j| needed[j]) {
            pass(format!("back_{id}"), id, &mut |c| {
                for &j in group.iter().rev() {
                    if needed[j] {
                        map(p, c, j, None, &active)
                    }
                }
            });
        }
    }
    if schedule.logits.is_some() {
        // The final cross entropy consumes the scores but does not
        // contribute to them. Stop before reading labels or seeding AD.
        schedule.prediction_passes = schedule
            .passes
            .iter()
            .position(|(_, domain)| *domain == seed)
            .ok_or("missing cross entropy pass")?;
    }
    code += &entry("evaluate", ty, 2);
    if tree {
        writeln!(
            code,
            " mov.{ty} val,{};\n setp.ge.u32 p,i,n;\n @p bra PAD;",
            number(0., single)
        )
        .unwrap()
    } else {
        code.push_str(" setp.ge.u32 p,i,n;\n @p ret;\n")
    }
    writeln!(code, " ld.global.u64 x,[info+{}];", address(seed, false)).unwrap();
    load(&mut code, ty, size, "val", "i");
    if tree {
        reduce(&mut code, ty, size)
    } else {
        store(&mut code, ty, size, "val", "y", "i");
        code.push_str(" ret;\n}\n");
    }
    emit_fold(&mut code, ty, size, tree);
    if single {
        sequence::updates(&mut code)
    } else {
        emit_sgd(&mut code)
    }
    if single {
        code.push_str("\n// optional variants\n");
        if let Some(logits) = schedule.logits {
            cache::emit(p, &groups, logits, &mut code, &mut schedule);
        }
        for (pass, (name, _)) in schedule.passes.iter().enumerate() {
            let Some((kind, index)) = name.split_once('_') else {
                continue;
            };
            let op = match kind {
                "product" => Product::Forward,
                "left" => Product::Left,
                "right" => Product::Right,
                _ => continue,
            };
            let c = index.parse::<usize>().unwrap();
            let s = &p.steps[c - 1];
            let Matmul(b) = s.op else { unreachable!() };
            if p.slots[c].len() == 3 {
                if matches!(op, Product::Forward)
                    && pass > 0
                    // P @ P would read other blocks' unfinished rows.
                    && b != s.src
                    && schedule.passes[pass - 1].1 == s.src
                    && s.src >= p.inputs.len()
                    && matches!(p.steps[s.src - 1].op, Causal)
                {
                    sequence::fuse(&mut code, &p.steps[s.src - 1], s.src, b, c);
                    schedule.fused.push((pass - 1, c));
                }
                continue;
            }
            if tree {
                mma::emit(&mut schedule.tensor, name, s.src, b, c, op);
            }
            let (src, axis) = tile::emit(&mut code, name, s.src, b, c, op);
            schedule.tiles.push((pass, src, axis));
        }
    }
    Ok(Kernel {
        ptx: code,
        shape,
        sum: true,
        grad: true,
        collapse: false,
        matrix: false,
        network: Some(schedule),
    })
}
