// Included only in generated Linux GPU executables. A private context owns
// all functions, allocations and events for this single-process invocation.
use std::{
    ffi::{CStr, CString, c_void},
    ptr::null_mut,
    time::Instant,
};
type Handle = *mut c_void;
#[link(name = "dl")]
unsafe extern "C" {
    fn dlopen(path: *const i8, flags: i32) -> Handle;
    fn dlsym(handle: Handle, name: *const i8) -> Handle;
}
fn library(names: &[&str]) -> ResultOf<Handle> {
    for name in names {
        let path = CString::new(*name).unwrap();
        let handle = unsafe { dlopen(path.as_ptr(), 2) };
        if !handle.is_null() {
            return Ok(handle);
        }
    }
    Err(format!(
        "cannot load {}; install the appropriate NVIDIA driver or optional library, or build --target cpu",
        names.join(" or ")
    ))
}
// Each signature below matches the named CUDA Driver API or cuBLAS ABI.
macro_rules! api{
    ($name:ident {$($symbol:ident($($arg:ty),*)),+ $(,)?})=>{
        struct $name{$($symbol:unsafe extern "C" fn($($arg),*)->i32),+}
        impl $name{
            fn load(lib:Handle)->ResultOf<Self>{
                Ok(Self{$($symbol:{
                    let p=unsafe{dlsym(lib,concat!(stringify!($symbol),"\0").as_ptr().cast())};
                    if p.is_null(){return Err(format!("missing GPU entry point {}",stringify!($symbol)))}
                    unsafe{std::mem::transmute::<Handle,unsafe extern "C" fn($($arg),*)->i32>(p)}
                }),+})
            }
        }
    }
}
api!(Driver{
    cuInit(u32),cuDeviceGet(*mut i32,i32),cuDeviceGetName(*mut i8,i32,i32),
    cuCtxCreate_v2(*mut Handle,u32,i32),cuCtxDestroy_v2(Handle),
    cuModuleLoadData(*mut Handle,*const c_void),cuModuleGetFunction(*mut Handle,Handle,*const i8),
    cuMemAlloc_v2(*mut u64,usize),cuMemcpyHtoD_v2(u64,*const c_void,usize),
    cuMemcpyDtoD_v2(u64,u64,usize),
    cuMemcpyDtoH_v2(*mut c_void,u64,usize),cuMemsetD32_v2(u64,u32,usize),
    cuLaunchKernel(Handle,u32,u32,u32,u32,u32,u32,u32,Handle,*mut Handle,*mut Handle),
    cuEventCreate(*mut Handle,u32),cuEventRecord(Handle,Handle),cuEventSynchronize(Handle),
    cuEventElapsedTime(*mut f32,Handle,Handle)
});
api!(Blas{
    cublasCreate_v2(*mut Handle),cublasDestroy_v2(Handle),
    cublasSgemm_v2(Handle,i32,i32,i32,i32,i32,*const f32,u64,i32,u64,i32,*const f32,u64,i32),
    cublasDgemm_v2(Handle,i32,i32,i32,i32,i32,*const f64,u64,i32,u64,i32,*const f64,u64,i32)
});
macro_rules! call{
    ($lib:ident.$name:ident($($arg:expr),*))=>{{
        let status=unsafe{($lib.$name)($($arg),*)};
        if status!=0{return Err(format!("{} failed (status {status})",stringify!($name)))}
    }}
}
struct Context<'a>(&'a Driver, Handle);
impl Drop for Context<'_> {
    fn drop(&mut self) {
        unsafe {
            (self.0.cuCtxDestroy_v2)(self.1);
        }
    }
}
struct Gemm(Blas, Handle);
impl Drop for Gemm {
    fn drop(&mut self) {
        unsafe {
            (self.0.cublasDestroy_v2)(self.1);
        }
    }
}
impl Driver {
    fn alloc(&self, bytes: usize) -> ResultOf<u64> {
        let mut ptr = 0;
        call!(self.cuMemAlloc_v2(&mut ptr, bytes.max(8)));
        Ok(ptr)
    }
    fn function(&self, module: Handle, name: &CStr) -> ResultOf<Handle> {
        let mut f = null_mut();
        call!(self.cuModuleGetFunction(&mut f, module, name.as_ptr()));
        Ok(f)
    }
    fn launch(&self, kernel: Handle, blocks: u32, threads: u32, args: [u64; 6]) -> ResultOf<()> {
        self.launch_with_bias(kernel, blocks, threads, args, 0)
    }
    fn launch_with_bias(
        &self,
        kernel: Handle,
        blocks: u32,
        threads: u32,
        args: [u64; 6],
        mut correction: u64,
    ) -> ResultOf<()> {
        let [mut x, mut y, n, mut flag, mut meta, mut grad] = args;
        let mut count = n as u32;
        // The driver reads as many parameter pointers as the entry declares.
        let mut params: [Handle; 7] = [
            (&raw mut x).cast(),
            (&raw mut y).cast(),
            (&raw mut count).cast(),
            (&raw mut flag).cast(),
            (&raw mut meta).cast(),
            (&raw mut grad).cast(),
            (&raw mut correction).cast(),
        ];
        call!(self.cuLaunchKernel(
            kernel,
            blocks,
            1,
            1,
            threads,
            1,
            1,
            0,
            null_mut(),
            params.as_mut_ptr(),
            null_mut()
        ));
        Ok(())
    }
}
fn execute(xs: Vec<Scalar>, dims: &str, bench: bool, session: bool) -> ResultOf<()> {
    let env = bind(INPUTS, xs.len(), dims)?;
    let shape = resolve(SHAPE, &env)?;
    let n = volume(&shape)?;
    Scalar::validate(&xs, None)?;
    let mut meta = shape.iter().map(|&d| d as u32).collect::<Vec<_>>();
    let mut offset = 0usize;
    let mut inputs = Vec::new();
    for input in INPUTS {
        let mut d = resolve(input, &env)?;
        inputs.push((offset, d.clone()));
        let mut steps = strides(&d);
        meta.push(offset as u32);
        offset += volume(&d)?;
        if TRANSPOSE {
            steps.swap(0, 1);
            d.swap(0, 1);
        }
        if MATRIX || NETWORK {
            continue;
        }
        meta.resize(meta.len() + shape.len() - d.len(), 0);
        for (s, k) in steps.into_iter().zip(d) {
            meta.push(if k == 1 { 0 } else { s as u32 });
        }
    }
    if MATRIX {
        let k = resolve(INPUTS[0], &env)?[1];
        meta = vec![shape[1] as u32, k as u32, (shape[0] * k) as u32];
    }
    let mut limits = vec![Vec::new(); inputs.len()];
    for &id in NONEMPTY_ROWS {
        if resolve(SLOTS[id], &env)?[1] == 0 {
            return Err("normalization needs a nonempty axis".into());
        }
    }
    for &(id, src, axis) in TOKEN_AXES {
        let limit = resolve(SLOTS[src], &env)?[axis];
        let (start, d) = &inputs[id];
        for &v in &xs[*start..*start + volume(d)?] {
            token(v.real(), limit)?;
        }
        limits[id].push(limit);
    }
    let driver = Driver::load(library(&["libcuda.so.1"])?)?;
    call!(driver.cuInit(0));
    let mut device = 0;
    call!(driver.cuDeviceGet(&mut device, 0));
    let mut name = [0i8; 256];
    call!(driver.cuDeviceGetName(name.as_mut_ptr(), 256, device));
    let mut ctx = null_mut();
    call!(driver.cuCtxCreate_v2(&mut ctx, 0, device));
    let _guard = Context(&driver, ctx);
    let blas = if BLAS {
        let lib = Blas::load(library(&[
            "libcublas.so.13",
            "libcublas.so.12",
            "libcublas.so",
        ])?)?;
        let mut handle = null_mut();
        call!(lib.cublasCreate_v2(&mut handle));
        Some(Gemm(lib, handle))
    } else {
        None
    };
    let mut module = null_mut();
    let source = CString::new(PTX).unwrap();
    call!(driver.cuModuleLoadData(&mut module, source.as_ptr().cast()));
    let map = driver.function(module, c"evaluate")?;
    let fold = if SUM {
        driver.function(module, c"fold")?
    } else {
        null_mut()
    };
    let size = size_of::<Scalar>();
    let bytes = size_of_val(xs.as_slice());
    let input = driver.alloc(bytes)?;
    let blocks = n.div_ceil(256).max(1);
    let out = driver.alloc(if TREE { blocks * size } else { n * size })?;
    let temp = driver.alloc(if TREE {
        blocks.div_ceil(256) * size
    } else {
        size
    })?;
    let result_shape = if GRAD {
        vec![
            TARGETS
                .iter()
                .map(|&(_, id)| volume(&inputs[id].1))
                .collect::<ResultOf<Vec<_>>>()?
                .iter()
                .sum(),
        ]
    } else if SUM {
        vec![]
    } else {
        shape.clone()
    };
    let count = volume(&result_shape)?;
    // Place requested adjoints first, in record order. A single download
    // returns all fields and a single memset clears the whole reverse arena.
    let mut adj_offsets = vec![0; SLOTS.len()];
    let mut total = 0;
    let mut table = Vec::<[u64; 4]>::new();
    let mut passes = Vec::new();
    if NETWORK {
        for (id, axes) in SLOTS.iter().enumerate() {
            let d = resolve(axes, &env)?;
            let len = volume(&d)?;
            let ptr = if id < inputs.len() {
                input + (inputs[id].0 * size) as u64
            } else {
                driver.alloc(len * size)?
            };
            table.push([
                ptr,
                0,
                d.first().copied().unwrap_or(1) as u64,
                d.get(1).copied().unwrap_or(1) as u64,
            ]);
        }
        for id in TARGETS
            .iter()
            .map(|t| t.1)
            .chain((0..SLOTS.len()).filter(|&id| !TARGETS.iter().any(|t| t.1 == id)))
        {
            adj_offsets[id] = total;
            total += volume(&resolve(SLOTS[id], &env)?)?;
        }
        for &(name, id) in PASSES {
            let kernel = driver.function(module, &CString::new(name).unwrap())?;
            passes.push((kernel, volume(&resolve(SLOTS[id], &env)?)?));
        }
    }
    let grad = if GRAD {
        driver.alloc(total.max(count) * size)?
    } else {
        0
    };
    for (row, offset) in table.iter_mut().zip(adj_offsets) {
        row[1] = grad + (offset * size) as u64;
    }
    let (data, bytes_meta): (*const c_void, usize) = if NETWORK {
        (table.as_ptr().cast(), size_of_val(table.as_slice()))
    } else {
        (meta.as_ptr().cast(), meta.len() * 4)
    };
    let metadata = driver.alloc(bytes_meta)?;
    call!(driver.cuMemcpyHtoD_v2(metadata, data, bytes_meta));
    let contributions = if COLLAPSE {
        driver.alloc(n * size)?
    } else {
        grad
    };
    let collapse = if COLLAPSE {
        driver.function(module, c"collapse")?
    } else {
        null_mut()
    };
    let flag = driver.alloc(4)?;
    let upload = |xs: &[Scalar]| -> ResultOf<()> {
        if bytes > 0 {
            call!(driver.cuMemcpyHtoD_v2(input, xs.as_ptr().cast(), bytes));
        }
        Ok(())
    };
    // Optional event boundaries are enabled only in a separate diagnostic
    // run after the normal --bench measurements.
    let dispatch = |count: usize, events: &[Handle]| -> ResultOf<()> {
        for (i, &(kernel, len)) in passes[..count].iter().enumerate() {
            if !events.is_empty() {
                call!(driver.cuEventRecord(events[i], null_mut()));
            }
            if len > 0 {
                driver.launch(
                    kernel,
                    len.div_ceil(256) as u32,
                    256,
                    [input, out, len as u64, flag, metadata, grad],
                )?;
            }
        }
        Ok(())
    };
    let predict = || -> ResultOf<()> {
        call!(driver.cuMemsetD32_v2(flag, 0, 1));
        dispatch(PREDICTION_PASSES, &[])?;
        let mut bad = 0u32;
        call!(driver.cuMemcpyDtoH_v2((&raw mut bad).cast(), flag, 4));
        if bad != 0 {
            return Err("non-finite GPU intermediate".into());
        }
        Ok(())
    };
    let launch = |reset: bool| -> ResultOf<u64> {
        if reset {
            call!(driver.cuMemsetD32_v2(flag, 0, 1));
        }
        if total > 0 {
            call!(driver.cuMemsetD32_v2(grad, 0, total * size / 4));
        }
        dispatch(passes.len(), &[])?;
        if let Some(Gemm(lib, handle)) = &blas
            && n > 0
            && meta[1] > 0
        {
            // Column-major Bᵀ Aᵀ occupies the same bytes as row-major A B.
            let (m, w, k) = (shape[0] as i32, shape[1] as i32, meta[1] as i32);
            let rhs = input + meta[2] as u64 * size as u64;
            if size == 4 {
                call!(
                    lib.cublasSgemm_v2(*handle, 0, 0, w, m, k, &1., rhs, w, input, k, &0., out, w)
                );
            } else {
                call!(
                    lib.cublasDgemm_v2(*handle, 0, 0, w, m, k, &1., rhs, w, input, k, &0., out, w)
                );
            }
        } else {
            driver.launch(
                map,
                blocks as u32,
                256,
                [input, out, n as u64, flag, metadata, contributions],
            )?;
        }
        if COLLAPSE {
            driver.launch(
                collapse,
                count.div_ceil(256).max(1) as u32,
                256,
                [contributions, grad, n as u64, flag, 0, count as u64],
            )?;
        }
        if !SUM {
            return Ok(out);
        }
        if !TREE {
            driver.launch(fold, 1, 1, [out, temp, n as u64, flag, metadata, grad])?;
            return Ok(temp);
        }
        let (mut from, mut to, mut count) = (out, temp, blocks);
        while count > 1 {
            let groups = count.div_ceil(256);
            driver.launch(
                fold,
                groups as u32,
                256,
                [from, to, count as u64, flag, metadata, grad],
            )?;
            count = groups;
            std::mem::swap(&mut from, &mut to);
        }
        Ok(from)
    };
    let download = |ptr: u64, result: &mut [Scalar]| -> ResultOf<Scalar> {
        let mut bad = 0u32;
        call!(driver.cuMemcpyDtoH_v2((&raw mut bad).cast(), flag, 4));
        if bad & 2 != 0 {
            return Err("GPU derivative undefined at zero".into());
        }
        if bad != 0 {
            return Err("non-finite GPU intermediate".into());
        }
        let mut loss = Scalar::default();
        if GRAD {
            call!(driver.cuMemcpyDtoH_v2((&raw mut loss).cast(), ptr, size));
            Scalar::validate(&[loss], None)?;
        }
        if !result.is_empty() {
            call!(driver.cuMemcpyDtoH_v2(
                result.as_mut_ptr().cast(),
                if GRAD { grad } else { ptr },
                result.len() * size
            ));
        }
        Scalar::validate(result, None)?;
        Ok(loss)
    };
    upload(&xs)?;
    if session {
        drop(xs);
        let mut state = Session {
            driver: &driver,
            module,
            input,
            inputs,
            flag,
            grad,
            limits,
            logits: LOGITS.map(|id| table[id]),
            adam: None,
            iteration: 0,
            backup: None,
            cached: None,
            result_shape,
        };
        return state.serve(launch, download, predict);
    }
    let mut result = vec![Scalar::default(); volume(&result_shape)?];
    download(launch(true)?, &mut result)?;
    if bench {
        let (mut start, mut stop) = (null_mut(), null_mut());
        call!(driver.cuEventCreate(&mut start, 0));
        call!(driver.cuEventCreate(&mut stop, 0));
        let mut gpu = [0.; 9];
        let mut transfers = [0.; 9];
        for i in 0..9 {
            call!(driver.cuEventRecord(start, null_mut()));
            launch(true)?;
            call!(driver.cuEventRecord(stop, null_mut()));
            call!(driver.cuEventSynchronize(stop));
            call!(driver.cuEventElapsedTime(&mut gpu[i], start, stop));
            let now = Instant::now();
            upload(&xs)?;
            download(launch(true)?, &mut result)?;
            transfers[i] = now.elapsed().as_secs_f64() * 1e6;
        }
        gpu.sort_by(f32::total_cmp);
        transfers.sort_by(f64::total_cmp);
        if NETWORK {
            let mut events = vec![null_mut(); passes.len() + 1];
            for e in &mut events {
                call!(driver.cuEventCreate(e, 0));
            }
            let mut times = vec![[0f32; 9]; passes.len()];
            for trial in 0..9 {
                if total > 0 {
                    call!(driver.cuMemsetD32_v2(grad, 0, total * size / 4));
                }
                dispatch(passes.len(), &events)?;
                let end = events[passes.len()];
                call!(driver.cuEventRecord(end, null_mut()));
                call!(driver.cuEventSynchronize(end));
                for (i, pair) in events.windows(2).enumerate() {
                    call!(driver.cuEventElapsedTime(&mut times[i][trial], pair[0], pair[1]));
                }
            }
            for ((name, _), mut t) in PASSES.iter().zip(times) {
                t.sort_by(f32::total_cmp);
                eprintln!("pass={name} us={:.3}", t[4] * 1000.);
            }
        }
        eprintln!(
            "{} n={n} resident_us={:.3} transfer_inclusive_us={:.3}",
            unsafe { CStr::from_ptr(name.as_ptr()) }.to_string_lossy(),
            gpu[4] * 1000.,
            transfers[4]
        );
    }
    println!("{}", format_result(&inputs, result_shape, result)?);
    Ok(())
}
fn main() -> ResultOf<()> {
    let mut args = std::env::args().skip(1);
    let mut dims = String::new();
    let mut bench = false;
    let mut session = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--dims" => dims = args.next().ok_or("missing dimensions")?,
            "--bench" => bench = true,
            "--session" => session = true,
            _ => return Err("expected [--dims m=2,n=3] [--bench|--session]".into()),
        }
    }
    if session && bench {
        return Err("choose --session or --bench".into());
    }
    let text = if session {
        let mut line = String::new();
        std::io::stdin()
            .read_line(&mut line)
            .map_err(|e| e.to_string())?;
        line
    } else {
        std::io::read_to_string(std::io::stdin()).map_err(|e| e.to_string())?
    };
    let mut words = text.split_whitespace();
    if session && words.next() != Some("load") {
        return Err("first session command must be load VALUES...".into());
    }
    let xs = parse_values(words)?;
    drop(text);
    execute(xs, &dims, bench, session)
}
