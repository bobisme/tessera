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
struct Session<'a> {
    driver: &'a Driver,
    module: Handle,
    input: u64,
    inputs: Vec<(usize, Vec<usize>)>,
    flag: u64,
    grad: u64,
    backup: Option<(Handle, u64)>,
    cached: Option<u64>,
    result_shape: Vec<usize>,
}
impl Session<'_> {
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
        self.cached = None;
        let driver = self.driver;
        if n > 0 {
            call!(driver.cuMemcpyHtoD_v2(ptr, values.as_ptr().cast(), size_of_val(values)));
        }
        Ok("ok".into())
    }
    fn step(
        &mut self,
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
        // Save the parameter once per command. A sticky error flag covers
        // every loss, gradient and update; only four bytes return to the host.
        for &(ptr, n, offset) in &params {
            call!(driver.cuMemcpyDtoD_v2(backup + offset, ptr, n * size_of::<Scalar>()));
        }
        let cached = self.cached.take();
        let batch = || -> ResultOf<u64> {
            let mut loss = match cached {
                Some(ptr) => ptr,
                None => launch(true)?,
            };
            for _ in 0..count {
                for &(ptr, n, offset) in &params {
                    driver.launch(
                        update,
                        n.div_ceil(256).max(1) as u32,
                        256,
                        [
                            ptr,
                            self.grad + offset,
                            n as u64,
                            self.flag,
                            0,
                            rate.to_bits(),
                        ],
                    )?;
                }
                // Validate the updated parameters too. The next iteration
                // consumes this gradient without another evaluation.
                loss = launch(false)?;
            }
            let mut bad = 0u32;
            call!(driver.cuMemcpyDtoH_v2((&raw mut bad).cast(), self.flag, 4));
            if bad & 2 != 0 {
                return Err("derivative undefined at zero".into());
            }
            if bad != 0 {
                return Err("non-finite training operation".into());
            }
            Ok(loss)
        };
        match batch() {
            Ok(ptr) => self.cached = Some(ptr),
            Err(error) => {
                for &(ptr, n, offset) in &params {
                    call!(driver.cuMemcpyDtoD_v2(ptr, backup + offset, n * size_of::<Scalar>()));
                }
                return Err(format!("{error}; batch rolled back"));
            }
        }
        Ok(format!("ok {count}"))
    }
    fn serve(
        &mut self,
        launch: impl Fn(bool) -> ResultOf<u64>,
        download: impl Fn(u64, &mut [Scalar]) -> ResultOf<Scalar>,
    ) -> ResultOf<()> {
        use std::io::{BufRead, Write};
        let mut stdout = std::io::stdout().lock();
        let mut reply = |s: &str| {
            writeln!(stdout, "{s}")
                .and_then(|_| stdout.flush())
                .map_err(|e| e.to_string())
        };
        reply("ready")?;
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
            let result = (|| -> ResultOf<String> {
                match (cmd,arg){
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
                    ("step",Some(s))=>{
                        let count=s.parse().map_err(|_|"expected step count")?;
                        let rate=words.next().ok_or("missing rate")?.parse().map_err(|_|"invalid rate")?;
                        if words.next().is_some(){return Err("expected step COUNT RATE".into())}
                        self.step(count,rate,&launch)
                    }
                    _=>Err("expected run, loss (grad), get INDEX, set INDEX VALUES..., step COUNT RATE (grad), or quit".into())
                }
            })();
            match result {
                Ok(s) => reply(&s)?,
                Err(e) => reply(&format!("error: {e}"))?,
            }
        }
        Ok(())
    }
}
