use std::{
    collections::BTreeMap,
    env,
    fmt::Write as _,
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
    time::Instant,
};
use tessera::indexed::Program;

struct Draw(u64);
impl Draw {
    fn pick(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1);
        (self.0 >> 32) % n
    }
}

fn fresh(i: usize, r: &mut Draw) -> (String, String) {
    let (expr, hand) = match i % 3 {
        0 => {
            let degree = 2 + r.pick(3);
            let op = if r.pick(2) == 0 { "+" } else { "-" };
            let factor = |x: &str| format!("({} {op} {x})", vec![x; degree as usize].join("*"));
            (
                format!("{}*{}", factor("x[i]"), factor("x[j]")),
                format!(
                    r#"
            let z=|x:i64|x.pow({degree}) {op} x;
            let mut s=xs[..w].iter().copied().map(z).sum::<i64>();
            out.push(s*s);
            for (&a,&b) in xs.iter().zip(&xs[w..]){{s+=z(b)-z(a);out.push(s*s);}}"#
                ),
            )
        }
        1 => (
            "(x[i]²-x[j]²)²".into(),
            r#"
            let mut a=0;let mut b=0;
            for (i,&v) in xs.iter().enumerate(){
                let x=v*v;let y=if i<w{0}else{xs[i-w].pow(2)};
                a+=x-y;b+=x*x-y*y;
                if i+1>=w{out.push(2*(w as i64*b-a*a));}
            }"#
            .to_string(),
        ),
        _ => (
            "(((x[i]-x[j])²)²)²".into(),
            r#"
            let mut s=[0i64;8];
            for (i,&x) in xs.iter().enumerate(){
                let y=if i<w{0}else{xs[i-w]};
                let (mut a,mut b)=(1,1);
                for k in &mut s{a*=x;b*=y;*k+=a-b;}
                if i+1>=w{
                    let [a,b,c,d,e,f,g,h]=s;
                    out.push(2*(w as i64*h-8*a*g+28*b*f-56*c*e+35*d*d));
                }
            }"#
            .to_string(),
        ),
    };
    (
        format!("f(x) ← ∑i,j {expr}"),
        format!(
            "pub fn solve(xs:&[i64],w:usize)->Vec<i64>{{let mut out=Vec::with_capacity(xs.len()-w+1);{hand} out}}"
        ),
    )
}

fn main() {
    let args = env::args().collect::<Vec<_>>();
    let out = Path::new(&args[1]);
    fs::create_dir(out).unwrap();
    fs::write(out.join("seed.txt"), format!("{}\n", args[2])).unwrap();
    let mut draw = Draw(args[2].parse().unwrap());
    let mut log = fs::File::create(out.join("results.tsv")).unwrap();
    writeln!(log,"case\twidth\tradius\tclasses\tentries\tselected\tplan_ns\tRust\tMoments\tHistogram\tLookup\tlean\tsource").unwrap();
    for i in 0..18 {
        let (id, w, r, src, hand) = if i < 6 {
            let group = if i < 3 { "a" } else { "b" };
            let no = i % 3 + 1;
            let path = format!("performance/state/{group}/{no}");
            (
                format!("{group}{no}"),
                23,
                3,
                fs::read_to_string(format!("{path}.tes")).unwrap(),
                fs::read_to_string(format!("{path}.rs")).unwrap(),
            )
        } else {
            let (src, hand) = fresh(i, &mut draw);
            (
                format!("new{}", i - 5),
                9 + draw.pick(23) as usize,
                1 + draw.pick(3) as i64,
                src,
                hand,
            )
        };
        let mut replay = Draw(10101594788735519991);
        let rng = if i < 6 { &mut replay } else { &mut draw };
        let xs = (0..4096)
            .map(|_| rng.pick((2 * r + 1) as u64) as i64 - r)
            .collect::<Vec<_>>();
        let p = Program::parse(&src).unwrap();
        let expected = xs
            .windows(w)
            .map(|x| p.reference(x).unwrap()[0])
            .collect::<Vec<_>>();
        let start = Instant::now();
        let plan = p.domain_windows(-r, r, w).unwrap();
        let ns = start.elapsed().as_nanos();
        let mut code = format!(
            "const W:usize={w};\n{hand}\nfn hand(x:&[i64],w:usize)->Option<Vec<i64>>{{Some(solve(x,w))}}\n"
        );
        let mut runs = "(\"Rust\",hand),".to_string();
        for rep in plan.candidates() {
            assert_eq!(plan.run(rep, &xs).unwrap(), expected);
            writeln!(code, "mod m{rep:?}{{{}}}", plan.rust_for(rep).unwrap()).unwrap();
            write!(runs, "(\"{rep:?}\",m{rep:?}::sliding),").unwrap();
        }
        writeln!(
            code,
            "const RUNS:&[(&str,fn(&[i64],usize)->Option<Vec<i64>>)]=&[{runs}];"
        )
        .unwrap();
        code.push_str(include_str!("../performance/domain/runner.rs"));
        let rust = out.join(format!("{id}.rs"));
        let binary = out.join(&id);
        fs::write(&rust, code).unwrap();
        assert!(
            Command::new("rustc")
                .args(["--edition=2024", "-O", "-A", "non_snake_case"])
                .arg(rust)
                .arg("-o")
                .arg(&binary)
                .status()
                .unwrap()
                .success()
        );
        let mut child = Command::new(binary)
            .args(xs.iter().map(i64::to_string))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        for v in expected {
            writeln!(stdin, "{v}").unwrap();
        }
        drop(stdin);
        let result = child.wait_with_output().unwrap();
        assert!(result.status.success());
        let text = String::from_utf8(result.stdout).unwrap();
        let times = text
            .lines()
            .map(|l| l.split_once(' ').unwrap())
            .collect::<BTreeMap<_, _>>();
        let lean = out.join(format!("Proof{id}.lean"));
        fs::write(&lean, plan.lean().unwrap()).unwrap();
        let check = Command::new("timeout")
            .args(["30", "lean", "-DwarningAsError=true"])
            .arg(lean)
            .output()
            .unwrap();
        if !check.status.success() {
            fs::write(
                out.join(format!("{id}.log")),
                [check.stdout, check.stderr].concat(),
            )
            .unwrap();
        }
        writeln!(
            log,
            "{id}\t{w}\t{r}\t{}\t{}\t{:?}\t{ns}\t{}\t{}\t{}\t{}\t{}\t{}",
            plan.classes(),
            plan.table_len().unwrap_or(0),
            plan.preferred(),
            times["Rust"],
            times["Moments"],
            times["Histogram"],
            times.get("Lookup").unwrap_or(&"-"),
            if check.status.success() {
                "pass"
            } else {
                "fail"
            },
            src.trim()
        )
        .unwrap();
    }
}
