use super::*;

impl DomainPlan<'_> {
    /// Emit the selected guarded kernel. None at runtime requests ordered
    /// replay, not an inference about the source result.
    pub fn rust(&self) -> String {
        self.rust_for(self.preferred()).unwrap()
    }
    pub fn rust_for(&self, rep: Representation) -> Option<String> {
        if rep == Moments {
            return Some(self.moments.as_ref()?.rust());
        }
        let index = match self.step {
            Some(1) => format!("x.wrapping_sub({}i64) as u64", self.alphabet[0]),
            Some(d) => format!(
                "{{let off=x.wrapping_sub({}i64) as u64; if off%{d}u64==0{{off/{d}u64}}else{{u64::MAX}}}}",
                self.alphabet[0]
            ),
            None => {
                let cases = self
                    .alphabet
                    .iter()
                    .enumerate()
                    .map(|(i, x)| format!("{x}=>{i}u64,"))
                    .collect::<String>();
                format!("match x{{{cases}_=>u64::MAX}}")
            }
        };
        let mut out = format!(
            r#"pub fn sliding(xs:&[i64],w:usize)->Option<Vec<i64>>{{
    if w!={}{{return None;}}
    if xs.len()<w{{return Some(vec![]);}}
    let position=|x:i64|{index};
    if xs.iter().any(|&x|position(x)>={}){{return None;}}
    let idx=|x|position(x) as usize;
    let mut result=Vec::with_capacity(xs.len()-w+1);
"#,
            self.width,
            self.classes.len()
        );
        if rep == Lookup {
            let t = self.table.as_ref()?;
            let weights = self
                .classes
                .iter()
                .map(|&i| t.weights[i])
                .collect::<Vec<_>>();
            writeln!(
                out,
                r#"
    const WEIGHTS:[usize;{}]={weights:?};
    const VALUES:[i64;{}]={:?};
    let code=|x:i64|WEIGHTS[idx(x)];
    let mut k=xs[..w].iter().map(|&x|code(x)).sum::<usize>();
    result.push(VALUES[k]);
    for (&x,&y) in xs.iter().zip(&xs[w..]){{
        k=k-code(x)+code(y);
        result.push(VALUES[k]);
    }}"#,
                weights.len(),
                t.values.len(),
                t.values
            )
            .unwrap();
        } else {
            let n = self.classes();
            writeln!(
                out,
                r#"
    const CLASSES:[usize;{}]={:?};
    const H:[[i64;{n}];{n}]={:?};
    let class=|x:i64|CLASSES[idx(x)];
    let term=|a:usize,c:&[i64;{n}]|H[a][a]/2+(0..{n}).map(|j|H[a][j]*c[j]).sum::<i64>();
    let mut counts=[0i64;{n}];
    let mut score=0i64;
    for &x in &xs[..w]{{
        let a=class(x);
        score+=term(a,&counts);
        counts[a]+=1;
    }}
    result.push(score);
    for (&x,&y) in xs.iter().zip(&xs[w..]){{
        let (a,b)=(class(x),class(y));
        if a!=b{{
            counts[a]-=1;
            score-=term(a,&counts);
            score+=term(b,&counts);
            counts[b]+=1;
        }}
        result.push(score);
    }}"#,
                self.classes.len(),
                self.classes,
                self.h
            )
            .unwrap();
        }
        out.push_str("\n    Some(result)\n}\n");
        Some(out)
    }
    // Check the *full* alphabet, not just representatives. The diagonal
    // is included, since cancelling off-diagonal terms do not determine it.
    pub fn lean(&self) -> Result<String, String> {
        let mut out = include_str!("../../../verification/Indexed.lean").to_owned();
        out.push_str(
            include_str!("../../../verification/Finite.lean").trim_start_matches("import Indexed"),
        );
        let alphabet = &self.alphabet;
        writeln!(out,"\nnamespace Indexed.Example\nset_option maxRecDepth 4096\nset_option maxHeartbeats 4000000\ndef alphabet : List Int := {alphabet:?}\ndef classes : List Nat := {:?}\ndef h : List (List Int) := {:?}\ndef idx (x : Int) := classes[alphabet.idxOf x]!\ndef f (x y : Int) : Int :=",self.classes,self.h).unwrap();
        let nodes = &self.program.fields[0].1.nodes;
        for (i, op) in nodes.iter().enumerate() {
            let term = match op {
                Op::Read(k) => ["x", "y"][*k].to_owned(),
                Op::Add(a, b) => format!("v{a}+v{b}"),
                Op::Sub(a, b) => format!("v{a}-v{b}"),
                Op::Mul(a, b) => format!("v{a}*v{b}"),
            };
            writeln!(out, "  let v{i} := {term}").unwrap();
        }
        writeln!(out, "  v{}\n", nodes.len() - 1).unwrap();
        out.push_str(
            r#"
theorem profiles : ∀ x ∈ alphabet, ∀ y ∈ alphabet,
    h[idx x]![idx y]! = f x y + f y x := by
  have hh : (alphabet.all fun x => alphabet.all fun y =>
      h[idx x]![idx y]! == f x y + f y x) = true := by decide +kernel
  simpa only [List.all_eq_true, beq_iff_eq] using hh
"#,
        );
        if let Some(t) = &self.table
            && alphabet.len().saturating_pow(self.width as u32) <= 512
            && self.width <= 16
        {
            writeln!(
                out,
                r#"
def weights : List Int := {:?}
def values : List Int := {:?}
def weight (x : Int) := weights[idx x]!
theorem lookup (xs : List Int) (len : xs.length = {}) (dom : ∀ x ∈ xs, x ∈ alphabet) :
    values[(total xs weight).toNat]? = some (pairs xs f) := by
  have hh : ((words alphabet {}).all fun ys =>
      values[(total ys weight).toNat]? == some (pairs ys f)) = true := by decide +kernel
  have hx := coversWords alphabet xs dom
  rw [len] at hx
  exact beq_iff_eq.mp (List.all_eq_true.mp hh xs hx)
"#,
                t.weights, t.values, self.width, self.width
            )
            .unwrap();
        } else if self.table.is_some() {
            out.push_str(
                "-- Lookup values checked by Rust only; exhaustive Lean export exceeds budget.\n",
            );
        }
        out.push_str("end Indexed.Example\n");
        Ok(out)
    }
}
