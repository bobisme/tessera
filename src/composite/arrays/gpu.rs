//! Lower a checked, single-output array graph to driver-JIT PTX.
//! The compiler never opens a device. Only generated executables do so.
use super::*;
mod network;

struct Kernel {
    ptx: String,
    shape: Shape,
    sum: bool,
    grad: bool,
    collapse: bool,
    matrix: bool,
    network: Option<network::Schedule>,
}

fn entry(name: &str, ty: &str, regs: usize) -> String {
    let extra = if name == "adamw" {
        ", .param .u64 correction"
    } else {
        ""
    };
    format!(
        r#"
.visible .entry {name}(.param .u64 input, .param .u64 output, .param .u32 count,
                      .param .u64 bad, .param .u64 meta, .param .u64 gradient{extra})
{{
 .reg .pred p, fail;
 .reg .b32 i, n, lane, block, a, b, c, j, k, h, t, u, row, col, width;
 .reg .b64 x,y,z,ptr,flag,info;
 .reg .{ty} v<{regs}>, g<{regs}>, tmp, val, acc;
 ld.param.u64 x,[input];
 ld.param.u64 y,[output];
 ld.param.u64 z,[gradient];
 ld.param.u64 flag,[bad];
 ld.param.u64 info,[meta];
 ld.param.u32 n,[count];
 mov.u32 lane,%tid.x;
 mov.u32 block,%ctaid.x;
 mad.lo.u32 i,block,256,lane;
"#
    )
}
fn check(code: &mut String, ty: &str, v: &str) {
    writeln!(
        code,
        " testp.finite.{ty} fail,{v};\n @!fail atom.global.or.b32 u,[flag],1;"
    )
    .unwrap();
}
fn store(code: &mut String, ty: &str, size: usize, v: &str, base: &str, index: &str) {
    writeln!(
        code,
        " mul.wide.u32 ptr,{index},{size};\n add.u64 ptr,{base},ptr;\n st.global.{ty} [ptr],{v};"
    )
    .unwrap()
}
fn load(code: &mut String, ty: &str, size: usize, v: &str, index: &str) {
    writeln!(
        code,
        " mul.wide.u32 ptr,{index},{size};\n add.u64 ptr,x,ptr;\n ld.global.{ty} {v},[ptr];"
    )
    .unwrap()
}
fn reduce(code: &mut String, ty: &str, size: usize) {
    // All lanes participate, with out-of-range lanes initialized to +0.
    writeln!(code,"PAD:\n .shared .align 8 .b8 scratch[{}];\n mov.u32 h,scratch;\n mad.lo.u32 a,lane,{size},h;\n st.shared.{ty} [a],val;",256*size).unwrap();
    for delta in [128, 64, 32, 16, 8, 4, 2, 1] {
        writeln!(code," bar.sync 0;\n setp.lt.u32 p,lane,{delta};\n add.u32 b,a,{};\n @p ld.shared.{ty} tmp,[b];\n @p add.rn.{ty} val,val,tmp;\n @p st.shared.{ty} [a],val;",delta*size).unwrap();
    }
    code.push_str(" setp.ne.u32 p,lane,0;\n @p ret;\n");
    check(code, ty, "val");
    store(code, ty, size, "val", "y", "block");
    code.push_str(" ret;\n}\n");
}
fn number(x: f64, single: bool) -> String {
    if single {
        format!("0f{:08X}", (x as f32).to_bits())
    } else {
        format!("0d{:016X}", x.to_bits())
    }
}
fn unsupported(line: usize) -> String {
    format!("line {line}: unsupported GPU graph; use --target cpu")
}
impl Plan {
    fn gpu_kernel(&self, tree: bool) -> ResultOf<Kernel> {
        if !self.guards.is_empty()
            || self
                .steps
                .iter()
                .any(|step| !step.reshape_axes.is_empty() || step.broadcast_check.is_some())
        {
            return Err(
                "runtime shape checks or extents from typed array calls require --target cpu"
                    .into(),
            );
        }
        if self.structured {
            return Err("structured outputs require --target cpu".into());
        }
        if !self.inputs[0].real {
            return Err("GPU requires F32 or Real arrays".into());
        }
        if self.steps.iter().any(|s| matches!(s.op, Grad(_)))
            && (self.inputs[0].single
                || self.outputs.len() != 1
                || self.outputs[0].0 != "result"
                || self
                    .steps
                    .iter()
                    .any(|s| matches!(s.op, Matmul(_) | Unary(_) | Binary("/", _))))
        {
            return network::compile(self, tree);
        }
        let [(field, result)] = self.outputs.as_slice() else {
            return Err("GPU requires one result".into());
        };
        if field != "result" || *result != self.steps.len() {
            return Err("GPU requires a single final expression".into());
        }
        let single = self.inputs[0].single;
        let (ty, size) = if single { ("f32", 4) } else { ("f64", 8) };
        let zero = number(0., single);
        let mut code = String::from(".version 7.0\n.target sm_70\n.address_size 64\n");
        code += &entry("evaluate", ty, self.slots.len() + 1);
        let mut end = *result;
        let grad = if let Some(Step {
            op: Grad(loss),
            src,
            ..
        }) = self.steps.last()
        {
            if *loss + 1 != end {
                return Err("GPU grad requires an immediately preceding sum".into());
            }
            end = *loss;
            Some(*src)
        } else {
            None
        };
        let sum = end > 0 && matches!(self.steps[end - 1].op, Sum);
        if sum {
            let src = self.steps[end - 1].src;
            if src + 1 != end {
                return Err("GPU sum must consume the last map".into());
            }
            end = src;
        }
        if grad.is_some() && !sum {
            return Err("GPU grad requires a sum of pointwise operations".into());
        }
        if tree && !sum {
            return Err("cuda-tree requires a sum".into());
        }
        let shape = self.slots[end].clone();
        if shape.is_empty() {
            return Err("GPU requires a non-scalar map domain".into());
        }
        let matrix = end > 0 && matches!(self.steps[end - 1].op, Matmul(_));
        let collapse = grad.is_some_and(|id| self.inputs[id].shape != shape);
        if let Some(id) = grad
            && collapse
        {
            // With one use the per-element contributions can be accumulated
            // in logical row order, matching the CPU broadcast pullback.
            let edges = self.steps[..end]
                .iter()
                .filter(|s| matches!(s.op,Binary(_,b) if b==id || s.src==id))
                .count();
            if !shape.ends_with(&self.inputs[id].shape) || edges != 1 {
                return Err(
                    "GPU broadcast grad needs a single use of a trailing parameter shape".into(),
                );
            }
        }
        let kernel = |ptx| Kernel {
            ptx,
            shape: shape.clone(),
            sum,
            grad: grad.is_some(),
            collapse,
            network: None,
            matrix,
        };
        if tree {
            writeln!(code, " mov.{ty} val,{zero};").unwrap()
        }
        writeln!(
            code,
            " setp.ge.u32 p,i,n;\n @p {};",
            if tree { "bra PAD" } else { "ret" }
        )
        .unwrap();
        if matrix {
            if sum
                || self.inputs.len() != 2
                || shape.len() != 2
                || end != 2
                || self.steps[1].src != 0
                || !matches!(self.steps[1].op, Matmul(1))
            {
                return Err("GPU matrix path expects a single rank-two A @ B".into());
            }
            writeln!(code," ld.global.u32 width,[info];\n ld.global.u32 k,[info+4];\n ld.global.u32 b,[info+8];\n div.u32 row,i,width;\n rem.u32 col,i,width;\n mul.lo.u32 a,row,k;\n add.u32 b,b,col;\n mov.{ty} acc,{zero};\n mov.u32 j,0;\nDOT:\n setp.ge.u32 p,j,k;\n @p bra DONE;").unwrap();
            load(&mut code, ty, size, "tmp", "a");
            load(&mut code, ty, size, "val", "b");
            writeln!(code," mul.rn.{ty} tmp,tmp,val;\n add.rn.{ty} acc,acc,tmp;\n add.u32 a,a,1;\n add.u32 b,b,width;\n add.u32 j,j,1;\n bra DOT;\nDONE:").unwrap();
            check(&mut code, ty, "acc");
            store(&mut code, ty, size, "acc", "y", "i");
            code.push_str(" ret;\n}\n");
            return Ok(kernel(code));
        }
        // Input metadata: element offset, then one logical stride per output
        // axis (zero for a broadcast). Dense operands require only an offset.
        let rank = shape.len();
        let transpose = end == 1
            && self.inputs.len() == 1
            && matches!(self.steps[0].op, Swap(0, 1) | Swap(1, 0))
            && rank == 2;
        for (id, input) in self.inputs.iter().enumerate() {
            if !transpose && broadcast(&input.shape, &shape, false)? != shape {
                return Err("GPU input does not broadcast to result".into());
            }
            let base = (rank + id * (rank + 1)) * 4;
            writeln!(code, " ld.global.u32 a,[info+{base}];").unwrap();
            if input.shape == shape && !transpose {
                code.push_str(" add.u32 a,a,i;\n");
            } else {
                code.push_str(" mov.u32 j,i;\n");
                for h in (0..rank).rev() {
                    writeln!(code," ld.global.u32 b,[info+{}];\n rem.u32 c,j,b;\n div.u32 j,j,b;\n ld.global.u32 t,[info+{}];\n mad.lo.u32 a,c,t,a;",h*4,base+4*(h+1)).unwrap();
                }
            }
            load(&mut code, ty, size, &format!("v{id}"), "a");
        }
        for (idx, s) in self.steps[..end].iter().enumerate() {
            let (id, a) = (idx + 1, s.src);
            match s.op {
                Argument(_) => continue,
                Literal(x) => writeln!(code, " mov.{ty} v{id},{};", number(x, single)).unwrap(),
                Swap(..) if transpose => writeln!(code, " mov.{ty} v{id},v0;").unwrap(),
                Binary(op, b) => {
                    if self.slots[id] != shape {
                        return Err(unsupported(s.line));
                    }
                    let inst = match op {
                        "+" => "add",
                        "-" => "sub",
                        "*" => "mul",
                        "/" => "div",
                        _ => unreachable!(),
                    };
                    writeln!(code, " {inst}.rn.{ty} v{id},v{a},v{b};").unwrap();
                }
                Unary(op @ ("sqrt" | "abs")) if grad.is_none() && self.slots[id] == shape => {
                    let inst = if op == "sqrt" { "sqrt.rn" } else { "abs" };
                    writeln!(code, " {inst}.{ty} v{id},v{a};").unwrap();
                }
                _ => return Err(unsupported(s.line)),
            }
            check(&mut code, ty, &format!("v{id}"));
        }
        if let Some(target) = grad {
            let mut active = vec![false; end + 1];
            active[target] = true;
            for (j, s) in self.steps[..end].iter().enumerate() {
                if let Binary(_, b) = s.op {
                    active[j + 1] = active[s.src] || active[b];
                }
            }
            for j in 0..=end {
                writeln!(code, " mov.{ty} g{j},{zero};").unwrap();
            }
            writeln!(code, " mov.{ty} g{end},{};", number(1., single)).unwrap();
            let mut needed = vec![false; end + 1];
            needed[end] = true;
            for (j, s) in self.steps[..end].iter().enumerate().rev() {
                let id = j + 1;
                if !needed[id] {
                    continue;
                }
                let Binary(op, b) = s.op else { continue };
                for (right, dst, other) in [(false, s.src, b), (true, b, s.src)] {
                    if !active[dst] {
                        continue;
                    }
                    needed[dst] = true;
                    match op {
                        "*" => writeln!(code, " mul.rn.{ty} tmp,g{id},v{other};"),
                        "-" if right => writeln!(code, " neg.{ty} tmp,g{id};"),
                        "/" => return Err(unsupported(s.line)),
                        _ => writeln!(code, " mov.{ty} tmp,g{id};"),
                    }
                    .unwrap();
                    writeln!(code, " add.rn.{ty} g{dst},g{dst},tmp;").unwrap();
                    check(&mut code, ty, &format!("g{dst}"));
                }
            }
            store(&mut code, ty, size, &format!("g{target}"), "z", "i");
        }
        if tree {
            writeln!(code, " mov.{ty} val,v{end};").unwrap();
            reduce(&mut code, ty, size);
        } else {
            store(&mut code, ty, size, &format!("v{end}"), "y", "i");
            code.push_str(" ret;\n}\n");
        }
        if sum {
            emit_fold(&mut code, ty, size, tree);
        }
        if collapse {
            // One lane per parameter, reading consecutive rows at a fixed
            // column. z carries the number of parameter elements.
            code += &entry("collapse", "f64", 2);
            code.push_str(" cvt.u32.u64 width,z;\n setp.ge.u32 p,i,width;\n @p ret;\n mov.u32 j,i;\n mov.f64 acc,0d0000000000000000;\nROWS:\n setp.ge.u32 p,j,n;\n @p bra FINISHED;\n");
            load(&mut code, "f64", 8, "tmp", "j");
            code.push_str(" add.rn.f64 acc,acc,tmp;\n add.u32 j,j,width;\n bra ROWS;\nFINISHED:\n");
            check(&mut code, "f64", "acc");
            store(&mut code, "f64", 8, "acc", "y", "i");
            code.push_str(" ret;\n}\n");
        }
        if grad.is_some() {
            emit_sgd(&mut code);
        }
        Ok(kernel(code))
    }
}
impl Program {
    /// Report the first ineligible operation before generating any target code.
    fn check_primitive_target(&self, target: &str) -> Result<(), crate::ExecutionFailure> {
        for (i, node) in self.graph.nodes.iter().enumerate() {
            let primitive = match (&self.scalars, &self.arrays) {
                (Some(plan), _) => plan.primitive(i),
                (_, Some(plan)) => plan.steps[i].primitive(),
                _ => node.op.primitive(),
            };
            if let Some(p) = primitive
                && !p.targets.contains(&target)
            {
                let failure = crate::ExecutionFailure::unsupported_target(
                    p.name,
                    target,
                    format!("{} requires --target {}", p.name, p.targets.join(" or ")),
                );
                return Err(self.graph.operation_failure(node, failure));
            }
        }
        if self.scalar_inputs() {
            return Err(crate::ExecutionFailure::unsupported_target(
                "build",
                target,
                "scalar entries require --target cpu",
            ));
        }
        Ok(())
    }

    pub fn ptx(&self, tree: bool) -> Result<String, String> {
        self.check_primitive_target(if tree { "cuda-tree" } else { "cuda" })
            .map_err(|e| e.to_string())?;
        Ok(self.real_plan()?.gpu_kernel(tree)?.ptx)
    }
    pub fn gpu_rust(&self, target: &str) -> Result<String, String> {
        self.gpu_rust_with_failure(target)
            .map_err(|e| e.to_string())
    }
    pub fn gpu_rust_with_failure(&self, target: &str) -> Result<String, crate::ExecutionFailure> {
        let unsupported =
            |why: String| crate::ExecutionFailure::unsupported_target("build", target, why);
        if !matches!(target, "cuda" | "cuda-tree" | "cublas") {
            return Err(unsupported("unknown GPU target".into()));
        }
        self.check_primitive_target(target)?;
        let p = self.real_plan().map_err(unsupported)?;
        let tree = target == "cuda-tree";
        let k = p.gpu_kernel(tree).map_err(unsupported)?;
        let blas = target == "cublas";
        if blas && !k.matrix {
            return Err(unsupported("cublas requires a matrix product".into()));
        }
        let inputs = p
            .inputs
            .iter()
            .map(|x| format!("&{:?}", x.shape))
            .collect::<Vec<_>>()
            .join(",");
        let transpose =
            k.network.is_none() && p.steps.first().is_some_and(|s| matches!(s.op, Swap(..)));
        let mut schedule = k.network.unwrap_or_default();
        if schedule.targets.is_empty() && k.grad {
            schedule
                .targets
                .push(("result".to_string(), p.steps.last().unwrap().src));
        }
        let shapes = schedule
            .shapes
            .iter()
            .map(|shape| format!("&{shape:?}"))
            .collect::<Vec<_>>()
            .join(",");
        Ok(format!(
            r#"#![allow(dead_code,non_snake_case)]
{PATH_RUNTIME}
mod array_view {{
{}
}}
use array_view::strides;
{}
type Scalar={};
const INPUTS:&[&[&str]]=&[{inputs}];
const SHAPE:&[&str]=&{:?};
const PTX:&str={:?};
const TREE:bool={tree};
const SUM:bool={};
const GRAD:bool={};
const COLLAPSE:bool={};
const TARGETS:&[(&str,usize)]=&{:?};
const SLOTS:&[&[&str]]=&[{shapes}];
const PASSES:&[(&str,usize)]=&{:?};
const TILES:&[(usize,usize,usize)]=&{:?};
const RESHAPES:&[(usize,usize)]=&{:?};
const TENSOR_PTX:&str={:?};
const FUSED:&[(usize,usize)]=&{:?};
const CACHE_INPUT:Option<usize>={:?};
const CACHE_COLUMNS:&[usize]=&{:?};
const NETWORK:bool=!SLOTS.is_empty();
const TOKEN_AXES:&[(usize,usize,usize)]=&{:?};
const LOGITS:Option<usize>={:?};
const PREDICTION_PASSES:usize={};
const NONEMPTY_ROWS:&[usize]=&{:?};
const MATRIX:bool={};
const TRANSPOSE:bool={transpose};
const BLAS:bool={blas};
const GPU_TARGET:&str={target:?};
{}
{}
{}
"#,
            include_str!("../../array_view.rs"),
            concat!(
                "#[allow(dead_code)]\nmod vector_input {\n",
                include_str!("../../vector_input.rs"),
                "\n}\n",
                include_str!("runtime.rs")
            ),
            if p.inputs[0].single { "f32" } else { "f64" },
            k.shape,
            k.ptx,
            k.sum,
            k.grad,
            k.collapse,
            schedule.targets,
            schedule.passes,
            schedule.tiles,
            schedule.reshapes,
            schedule.tensor,
            schedule.fused,
            schedule.cache,
            schedule.columns,
            schedule.token_axes,
            schedule.logits,
            schedule.prediction_passes,
            schedule.nonempty,
            k.matrix,
            include_str!("driver.rs"),
            include_str!("device_observation.rs"),
            include_str!("session.rs")
        ))
    }
}

fn emit_fold(code: &mut String, ty: &str, size: usize, tree: bool) {
    let zero = number(0., size == 4);
    *code += &entry("fold", ty, 2);
    if tree {
        writeln!(
            code,
            " mov.{ty} val,{zero};\n setp.ge.u32 p,i,n;\n @p bra PAD;"
        )
        .unwrap();
        load(code, ty, size, "val", "i");
        reduce(code, ty, size);
    } else {
        writeln!(
            code,
            " mov.{ty} acc,{zero};\nLOOP:\n setp.ge.u32 p,i,n;\n @p bra DONE;"
        )
        .unwrap();
        load(code, ty, size, "tmp", "i");
        writeln!(
            code,
            " add.rn.{ty} acc,acc,tmp;\n add.u32 i,i,1;\n bra LOOP;\nDONE:"
        )
        .unwrap();
        check(code, ty, "acc");
        writeln!(code, " st.global.{ty} [y],acc;\n ret;\n}}").unwrap();
    }
}
fn emit_sgd(code: &mut String) {
    // The host passes the parameter slice, gradient buffer, length,
    // sticky error flag, unused metadata and learning-rate bits.
    *code += &entry("sgd", "f64", 2);
    code.push_str(" setp.ge.u32 p,i,n;\n @p ret;\n mov.b64 tmp,z;\n");
    load(code, "f64", 8, "val", "i");
    code.push_str(" mul.wide.u32 ptr,i,8;\n add.u64 ptr,y,ptr;\n ld.global.f64 acc,[ptr];\n mul.rn.f64 acc,tmp,acc;\n sub.rn.f64 val,val,acc;\n");
    check(code, "f64", "val");
    store(code, "f64", 8, "val", "x", "i");
    code.push_str(" ret;\n}\n");
}
