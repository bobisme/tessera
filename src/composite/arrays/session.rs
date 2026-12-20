// One fixed layout per process. All launches and copies use the same
// default stream, so the next evaluation observes the last completed update.
fn parse_values<'a>(words: impl Iterator<Item = &'a str>) -> ResultOf<Vec<Scalar>> {
    words
        .map(|s| s.parse::<Scalar>().map_err(|e| e.to_string()))
        .collect()
}

fn format_result(
    inputs: &[(usize, Vec<usize>)],
    shape: Vec<usize>,
    values: Vec<Scalar>,
) -> ResultOf<String> {
    if !GRAD {
        return Ok(format!("⟨result: {}⟩", Tensor::new(shape, values)?));
    }
    let mut fields = Vec::new();
    let mut values = values.into_iter();
    for &(name, id) in TARGETS {
        let d = inputs[id].1.clone();
        let data = values.by_ref().take(volume(&d)?).collect();
        fields.push(format!("{name}: {}", Tensor::new(d, data)?));
    }
    Ok(format!("⟨{}⟩", fields.join(", ")))
}
struct Session<'a, const OBSERVE: bool> {
    driver: &'a Driver<OBSERVE>,
    timer: Option<BatchTimer<'a, OBSERVE>>,
    policy: Observe,
    batch_us: Option<f32>,
    summary: Summary,
    module: Handle,
    input: u64,
    inputs: Vec<(usize, Vec<usize>)>,
    flag: u64,
    grad: u64,
    limits: Vec<Vec<usize>>,
    logits: Option<[u64; 4]>,
    adam: Option<(Handle, u64, u64)>,
    iteration: u32,
    backup: Option<(Handle, u64)>,
    cached: Option<u64>,
    result_shape: Vec<usize>,
}
impl<const OBSERVE: bool> Session<'_, OBSERVE> {
    fn slice(&self, index: usize) -> ResultOf<(u64, usize)> {
        let (offset, shape) = self.inputs.get(index).ok_or("input index out of range")?;
        Ok((
            self.input + (*offset * size_of::<Scalar>()) as u64,
            volume(shape)?,
        ))
    }
    fn get(&self, index: usize) -> ResultOf<String> {
        let (ptr, n) = self.slice(index)?;
        let mut values = vec![Scalar::default(); n];
        let driver = self.driver;
        if n > 0 {
            call!(driver.cuMemcpyDtoH_v2(values.as_mut_ptr().cast(), ptr, n * size_of::<Scalar>()));
        }
        Ok(Tensor::new(self.inputs[index].1.clone(), values)?.to_string())
    }
    fn set(&mut self, index: usize, values: &[Scalar]) -> ResultOf<String> {
        let (ptr, n) = self.slice(index)?;
        if n != values.len() {
            return Err(format!("expected {n} elements, got {}", values.len()));
        }
        Scalar::validate(values, None)?;
        for &limit in &self.limits[index] {
            for &v in values {
                token(v.real(), limit)?;
            }
        }
        if TARGETS.iter().any(|&(_, id)| id == index) {
            self.reset_optimizer()?;
        }
        self.cached = None;
        let driver = self.driver;
        if n > 0 {
            call!(driver.cuMemcpyHtoD_v2(ptr, values.as_ptr().cast(), size_of_val(values)));
        }
        Ok("ok".into())
    }
    fn reset_optimizer(&mut self) -> ResultOf<()> {
        if let Some((_, moments, _)) = self.adam {
            let driver = self.driver;
            let n = volume(&self.result_shape)?;
            if n > 0 {
                call!(driver.cuMemsetD32_v2(moments, 0, 2 * n));
            }
        }
        self.iteration = 0;
        Ok(())
    }
    fn init_adam(&mut self) -> ResultOf<(Handle, u64, u64)> {
        if !GRAD || size_of::<Scalar>() != 4 {
            return Err("AdamW requires F32 gradients".into());
        }
        if let Some(buffers) = self.adam {
            return Ok(buffers);
        }
        let n = volume(&self.result_shape)?;
        let buffers = (
            self.driver.function(self.module, c"adamw")?,
            self.driver.alloc(n * 8)?,
            self.driver.alloc(n * 8)?,
        );
        self.adam = Some(buffers);
        self.reset_optimizer()?;
        Ok(buffers)
    }
    // The caller owns file I/O. Include the current batch as well as
    // weights so a restored session can immediately reproduce the next step.
    fn layout(&self) -> String {
        // Non-cryptographic compatibility tag for this generated program.
        // Optional execution variants preserve the reference graph.
        let reference = PTX.split("\n// optional variants\n").next().unwrap();
        let description = format!("{reference}{:?}{TARGETS:?}{PASSES:?}{SLOTS:?}", self.inputs);
        let tag = description.bytes().fold(14695981039346656037u64, |h, b| {
            (h ^ b as u64).wrapping_mul(1099511628211)
        });
        format!("tessera-adamw-v1-{tag:016x}")
    }
    fn state_counts(&self) -> ResultOf<(usize, usize)> {
        let (offset, d) = self.inputs.last().unwrap();
        Ok((offset + volume(d)?, 2 * volume(&self.result_shape)?))
    }
    fn snapshot(&mut self) -> ResultOf<String> {
        use std::fmt::Write;
        let (_, m, _) = self.init_adam()?;
        let driver = self.driver;
        let (inputs, moments) = self.state_counts()?;
        let mut text = format!("{} {}", self.layout(), self.iteration);
        for (ptr, len) in [(self.input, inputs), (m, moments)] {
            if len == 0 {
                continue;
            }
            let mut values = vec![0f32; len];
            call!(driver.cuMemcpyDtoH_v2(values.as_mut_ptr().cast(), ptr, len * 4));
            for v in values {
                write!(text, " {v}").unwrap();
            }
        }
        Ok(text)
    }
    fn restore<'a>(
        &mut self,
        tag: &str,
        mut words: impl Iterator<Item = &'a str>,
    ) -> ResultOf<String> {
        if tag != self.layout() {
            return Err("checkpoint graph or shape mismatch".into());
        }
        let step = words
            .next()
            .ok_or("missing optimizer step")?
            .parse::<u32>()
            .map_err(|_| "invalid optimizer step")?;
        let (inputs, moments) = self.state_counts()?;
        let values = parse_values(words)?;
        if values.len() != inputs + moments {
            return Err("wrong checkpoint length".into());
        }
        Scalar::validate(&values, None)?;
        for ((start, d), limits) in self.inputs.iter().zip(&self.limits) {
            for &limit in limits {
                for v in &values[*start..*start + volume(d)?] {
                    token(v.real(), limit)?;
                }
            }
        }
        if values[inputs..].chunks_exact(2).any(|pair| pair[1] < 0.) {
            return Err("negative second moment".into());
        }
        let (_, m, _) = self.init_adam()?;
        let driver = self.driver;
        self.cached = None;
        if inputs > 0 {
            call!(driver.cuMemcpyHtoD_v2(self.input, values.as_ptr().cast(), inputs * 4));
        }
        if moments > 0 {
            call!(driver.cuMemcpyHtoD_v2(m, values[inputs..].as_ptr().cast(), moments * 4));
        }
        self.iteration = step;
        Ok("ok".into())
    }
    fn step(
        &mut self,
        adam: bool,
        count: usize,
        rate: f64,
        launch: &impl Fn(bool) -> ResultOf<u64>,
    ) -> ResultOf<String> {
        if !GRAD {
            return Err("step requires a gradient program".into());
        }
        if !(1..=10000).contains(&count) || !rate.is_finite() || rate <= 0. {
            return Err("expected 1..10000 steps and a positive finite rate".into());
        }
        let rate_bits = if size_of::<Scalar>() == 4 {
            let v = rate as f32;
            if !v.is_finite() || v == 0. {
                return Err("rate outside F32 range".into());
            }
            v.to_bits() as u64
        } else {
            rate.to_bits()
        };
        let optimizer = if adam {
            self.iteration
                .checked_add(count as u32)
                .ok_or("AdamW step overflow")?;
            Some(self.init_adam()?)
        } else {
            None
        };
        let mut params = Vec::new();
        let mut bytes = 0;
        for &(_, id) in TARGETS {
            let (ptr, n) = self.slice(id)?;
            if n > 0 {
                params.push((ptr, n, bytes as u64));
            }
            bytes += n * size_of::<Scalar>();
        }
        let driver = self.driver;
        let (update, backup) = match self.backup {
            Some(pair) => pair,
            None => {
                let pair = (driver.function(self.module, c"sgd")?, driver.alloc(bytes)?);
                self.backup = Some(pair);
                pair
            }
        };
        let timer = self.timer.as_ref().filter(|timer| timer.mark(true));
        // Save the parameter once per command. A sticky error flag covers
        // every loss, gradient and update; only four bytes return to the host.
        for &(ptr, n, offset) in &params {
            call!(driver.cuMemcpyDtoD_v2(backup + offset, ptr, n * size_of::<Scalar>()));
        }
        if let Some((_, m, saved)) = optimizer
            && bytes > 0
        {
            call!(driver.cuMemcpyDtoD_v2(saved, m, 2 * bytes));
        }
        let cached = self.cached.take();
        let mut batch_us = None;
        let mut batch = || -> ResultOf<u64> {
            let mut loss = match cached {
                Some(ptr) => ptr,
                None => launch(true)?,
            };
            for j in 1..=count {
                // Avoid cancellation in 1 - beta^step for the early updates.
                let correction = if adam {
                    let t = f64::from(self.iteration + j as u32);
                    let bias = |beta: f64| ((-(t * beta.ln()).exp_m1()) as f32).to_bits() as u64;
                    bias(0.9) | (bias(0.999) << 32)
                } else {
                    0
                };
                for &(ptr, n, offset) in &params {
                    let (kernel, info) = if let Some((kernel, m, _)) = optimizer {
                        (kernel, m + offset * 2)
                    } else {
                        (update, 0)
                    };
                    driver.launch_with_bias(
                        kernel,
                        n.div_ceil(256).max(1) as u32,
                        256,
                        [
                            ptr,
                            self.grad + offset,
                            n as u64,
                            self.flag,
                            info,
                            rate_bits,
                        ],
                        correction,
                    )?;
                }
                // Validate the updated parameters too. The next iteration
                // consumes this gradient without another evaluation.
                loss = launch(false)?;
            }
            let mut bad = 0u32;
            let stopped = timer.filter(|timer| timer.mark(false));
            call!(driver.cuMemcpyDtoH_v2((&raw mut bad).cast(), self.flag, 4));
            // This existing status read is the only wait. An unavailable
            // interval remains unknown rather than triggering another wait.
            batch_us = stopped.and_then(BatchTimer::elapsed_us);
            if bad & 2 != 0 {
                return Err("derivative undefined at zero".into());
            }
            if bad != 0 {
                return Err("non-finite training operation".into());
            }
            Ok(loss)
        };
        let result = batch();
        self.batch_us = batch_us;
        match result {
            Ok(ptr) => {
                self.cached = Some(ptr);
                if adam {
                    self.iteration += count as u32
                } else if self.adam.is_some() {
                    self.reset_optimizer()?
                }
                if OBSERVE {
                    self.summary = self.summarize(ptr);
                }
            }
            Err(error) => {
                if let Some((_, m, saved)) = optimizer
                    && bytes > 0
                {
                    call!(driver.cuMemcpyDtoD_v2(m, saved, 2 * bytes));
                }
                for &(ptr, n, offset) in &params {
                    call!(driver.cuMemcpyDtoD_v2(ptr, backup + offset, n * size_of::<Scalar>()));
                }
                return Err(format!("{error}; batch rolled back"));
            }
        }
        Ok(format!("ok {count}"))
    }

    fn summarize(&self, loss: u64) -> Summary {
        // Separate, explicitly requested transfers after a successful step.
        // They do not belong to the application traffic or timed batch.
        let driver = self.driver;
        match self.policy {
            Observe::Metadata => Summary::NotRequested,
            Observe::Scalar => {
                let mut value = Scalar::default();
                let bytes = size_of::<Scalar>();
                let status = unsafe { (driver.cuMemcpyDtoH_v2)((&raw mut value).cast(), loss, bytes) };
                if status != 0 {
                    return Summary::ReadFailed(bytes);
                }
                let value = value.real();
                if !value.is_finite() {
                    return Summary::NonFinite(bytes);
                }
                Summary::Scalar { bytes, value }
            }
            Observe::Tensor => {
                let input = TARGETS[0].1;
                let Ok((ptr, len)) = self.slice(input) else {
                    return Summary::Unavailable;
                };
                if len == 0 {
                    return Summary::Unavailable;
                }
                if len > 65_536 / size_of::<Scalar>() {
                    return Summary::BudgetExceeded;
                }
                let mut values = vec![Scalar::default(); len];
                let bytes = size_of_val(values.as_slice());
                let status = unsafe { (driver.cuMemcpyDtoH_v2)(values.as_mut_ptr().cast(), ptr, bytes) };
                if status != 0 {
                    return Summary::ReadFailed(bytes);
                }
                let (mut min, mut max) = (f64::INFINITY, f64::NEG_INFINITY);
                for value in values {
                    let value = value.real();
                    if !value.is_finite() {
                        return Summary::NonFinite(bytes);
                    }
                    min = min.min(value);
                    max = max.max(value);
                }
                Summary::Tensor { bytes, input, min, max }
            }
        }
    }

    fn serve(
        &mut self,
        launch: impl Fn(bool) -> ResultOf<u64>,
        download: impl Fn(u64, &mut [Scalar]) -> ResultOf<Scalar>,
        predict: impl Fn(Option<u32>) -> ResultOf<()>,
    ) -> ResultOf<()> {
        use std::io::{BufRead, Write};
        let mut stdout = std::io::stdout().lock();
        let mut reply = |s: &str| {
            writeln!(stdout, "{s}")
                .and_then(|_| stdout.flush())
                .map_err(|e| e.to_string())
        };
        reply("ready")?;
        let mut next_row = 0u64;
        let index = |s: &str| {
            s.parse::<usize>()
                .map_err(|_| "expected zero-based input index".to_string())
        };
        for line in std::io::stdin().lock().lines() {
            let line = line.map_err(|e| e.to_string())?;
            let mut words = line.split_whitespace();
            let Some(cmd) = words.next() else { continue };
            let arg = words.next();
            if cmd == "quit" && arg.is_none() {
                reply("bye")?;
                break;
            }
            if matches!(cmd, "restore" | "set" | "step" | "adamw") {
                next_row = 0;
            }
            if OBSERVE {
                self.batch_us = None;
                self.summary = if self.policy != Observe::Metadata && matches!(cmd, "step" | "adamw") {
                    Summary::Unavailable
                } else {
                    Summary::NotRequested
                };
            }
            let result = (|| -> ResultOf<String> {
                match (cmd,arg){
                    ("snapshot",None)=>self.snapshot(),
                    ("restore",Some(tag))=>self.restore(tag,words),
                    ("run",None)=>{
                        let mut values=vec![Scalar::default();volume(&self.result_shape)?];
                        let ptr=match self.cached{Some(p)=>p,None=>launch(true)?};
                        download(ptr,&mut values)?;
                        if GRAD{self.cached=Some(ptr);}
                        format_result(&self.inputs,self.result_shape.clone(),values)
                    }
                    ("loss",None) if GRAD=>{
                        let ptr=match self.cached{Some(p)=>p,None=>launch(true)?};
                        let loss=download(ptr,&mut [])?;
                        self.cached=Some(ptr);
                        Ok(loss.to_string())
                    }
                    ("get",Some(s)) if words.next().is_none()=>self.get(index(s)?),
                    ("set",Some(s))=>self.set(index(s)?,&parse_values(words)?),
                    ("logits"|"append",index)=>{
                        let [ptr,_,rows,cols]=self.logits.ok_or("expected final crossEntropy")?;
                        if rows==0{return Err("empty sequence".into())}
                        let row=match index{
                            Some(s)=>s.parse::<u64>().map_err(|_|"expected logits row")?,
                            None if cmd=="logits"=>rows-1,
                            _=>return Err("expected logits [ROW]".into())
                        };
                        if row>=rows{return Err("logits row out of range".into())}
                        let driver=self.driver;
                        if cmd=="append"{
                            if std::env::var("TESSERA_GPU_TF32").as_deref()==Ok("1"){return Err("use full logits with TF32".into())}
                            let id=CACHE_INPUT.ok_or("graph does not support incremental decoding")?;
                            if row!=0 && row!=next_row{return Err("expected contiguous append after logits or append".into())}
                            let value=words.next().ok_or("expected append ROW TOKEN")?.parse::<Scalar>().map_err(|_|"invalid token")?;
                            if words.next().is_some(){return Err("expected append ROW TOKEN".into())}
                            for &limit in &self.limits[id]{token(value.real(),limit)?;}
                            let (address,len)=self.slice(id)?;
                            if row>=len as u64{return Err("token row out of range".into())}
                            self.cached=None;
                            call!(driver.cuMemcpyHtoD_v2(address+row*4,(&raw const value).cast(),4));
                            predict(Some(row as u32))?;
                        }else{
                            if words.next().is_some(){return Err("expected logits [ROW]".into())}
                            if self.cached.is_none(){predict(None)?;}
                        }
                        next_row=row+1;
                        let mut values=vec![Scalar::default();cols as usize];
                        call!(driver.cuMemcpyDtoH_v2(values.as_mut_ptr().cast(),ptr+row*cols*4,cols as usize*4));
                        Ok(Tensor::new(vec![cols as usize],values)?.to_string())
                    }
                    ("step"|"adamw",Some(s))=>{
                        let count=s.parse().map_err(|_|"expected step count")?;
                        let rate=words.next().ok_or("missing rate")?.parse().map_err(|_|"invalid rate")?;
                        if words.next().is_some(){return Err("expected step COUNT RATE".into())}
                        self.step(cmd=="adamw",count,rate,&launch)
                    }
                    _=>Err("expected run, loss, logits, get INDEX, set INDEX VALUES..., step/adamw COUNT RATE, snapshot, restore STATE, or quit".into())
                }
            })();
            if OBSERVE {
                let command = match cmd {
                    "snapshot" => "snapshot",
                    "restore" => "restore",
                    "run" => "run",
                    "loss" => "loss",
                    "get" => "get",
                    "set" => "set",
                    "logits" => "logits",
                    "append" => "append",
                    "step" => "step",
                    "adamw" => "adamw",
                    _ => "invalid",
                };
                self.driver.ledger.borrow().report(command, result.is_ok(), self.batch_us, self.summary);
            }
            match result {
                Ok(s) => reply(&s)?,
                Err(e) => {
                    next_row = 0;
                    reply(&format!("error: {e}"))?;
                }
            }
        }
        Ok(())
    }
}
