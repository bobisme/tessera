//! Generate eight contiguous output lanes. All offsets refer to the input
//! slice. Partial tiles use zero padding and a separate output mask.
use super::*;

fn tile(steps: &[Step], at: String) -> Option<String> {
    shifted(steps, &at, 0, false)
}
fn shifted(steps: &[Step], at: &str, offset: usize, align: bool) -> Option<String> {
    use stages::Feature::*;
    let Some((last, rest)) = steps.split_last() else {
        return Some(if align {
            match offset {
                0 => "first".into(),
                8 => "next".into(),
                _ => format!("_mm512_alignr_epi64::<{offset}>(next,first)"),
            }
        } else {
            format!("load(xs,{at}+{offset})")
        });
    };
    let x = shifted(rest, at, offset, align)?;
    Some(match last {
        Step::Map(Sign) => format!("_mm512_min_epi64(_mm512_max_epi64({x},minus),one)"),
        Step::Map(Abs) => format!("_mm512_abs_epi64({x})"),
        Step::Map(Positive) => format!("_mm512_max_epi64({x},zero)"),
        Step::Stage(Lag(k)) => format!(
            "_mm512_sub_epi64({},{x})",
            shifted(rest, at, offset.checked_add(*k)?, align)?
        ),
        _ => return None,
    })
}

impl Program {
    pub(super) fn wide(
        &self,
        steps: &[Step],
        original: &[Step],
        powers: &BTreeSet<usize>,
        rank: Option<(usize, usize, bool)>,
        body: &str,
    ) -> Option<(String, bool)> {
        use stages::Feature::*;
        if steps.len() > 12
            || steps
                .iter()
                .filter(|s| matches!(s, Step::Stage(Lag(_))))
                .count()
                > 3
            || powers.last().copied().unwrap_or(0) > 4
        {
            return None;
        }
        let mut init = String::new();
        let mut finish = String::new();
        let mut work = String::new();
        let pos = steps.contains(&Step::Map(Positive));
        let active = if pos {
            "mask & _mm512_cmpgt_epi64_mask(x,zero)"
        } else {
            "mask"
        };
        let mut size = "xs.len()".to_string();
        let mut fused_bound = false;
        let mut prefix = false;
        let mut align = false;
        let signs = matches!(steps, [Step::Map(Sign)] | [Step::Map(Sign), Step::Map(Abs)])
            && rank.is_none();
        let value = if signs {
            fused_bound = true;
            finish.push_str("let bound=1u128;");
            "load(xs,i)".into()
        } else if let Some(split) = steps
            .iter()
            .position(|s| matches!(s, Step::Stage(Scan | Window(_))))
        {
            let head = &steps[..split];
            if head.contains(&Step::Map(Positive)) {
                return None;
            }
            for &s in head {
                if let Step::Stage(Lag(k)) = s {
                    write!(size, ".saturating_sub({k})").unwrap();
                }
            }
            let mut x = match steps[split] {
                Step::Stage(Scan) => tile(head, "i".into())?,
                Step::Stage(Window(w)) if (1..=256).contains(&w) => {
                    let prior = w - 1;
                    let (it, filtered) = iterator(head)?;
                    if filtered {
                        return None;
                    }
                    write!(init,"let mut carry=_mm512_set1_epi64({it}.take({prior}).fold(0i64,i64::wrapping_add));let mut prev=zero;").unwrap();
                    write!(size, ".saturating_sub({prior})").unwrap();
                    let left = tile(head, "i".into())?;
                    let right = tile(head, format!("i+{prior}"))?;
                    format!(
                        "{{let cur={left};let out=_mm512_alignr_epi64::<7>(cur,prev);prev=cur;_mm512_sub_epi64({right},out)}}"
                    )
                }
                _ => return None,
            };
            if matches!(steps[split], Step::Stage(Scan)) {
                init.push_str("let mut carry=zero;");
            }
            prefix = true;
            x = format!(
                "{{let mut v={x};for_step!(v,7,254);for_step!(v,6,252);for_step!(v,4,240);let sum=_mm512_add_epi64(v,carry);carry=_mm512_add_epi64(carry,_mm512_permutexvar_epi64(_mm512_set1_epi64(7),v));sum}}"
            );
            for &s in &steps[split + 1..] {
                x = match s {
                    Step::Map(Abs) => format!("_mm512_abs_epi64({x})"),
                    Step::Map(Sign) => format!("_mm512_min_epi64(_mm512_max_epi64({x},minus),one)"),
                    Step::Map(Positive) => format!("_mm512_max_epi64({x},zero)"),
                    _ => return None,
                }
            }
            x
        } else {
            let mut offset = 0usize;
            for &s in steps {
                if let Step::Stage(Lag(k)) = s {
                    offset = offset.checked_add(k)?;
                }
            }
            if offset > 4096 {
                return None;
            }
            write!(size, ".saturating_sub({offset})").unwrap();
            if rank.is_none() {
                fused_bound = true;
                align = (1..=8).contains(&offset);
                init.push_str("let mut peak=one;");
                work.push_str("peak=_mm512_max_epu64(peak,_mm512_abs_epi64(load(xs,i)));");
                finish.push_str("let bound=(_mm512_reduce_max_epu64(peak) as u128).max(magnitude(&xs[nout..]));");
            }
            tile(steps, "i".into())?
        };
        let mut checks = "if bound>i64::MAX as u128{return None}".to_string();
        if steps != original {
            write!(checks, "{{{}}}", guard(original)).unwrap();
        }
        checks.push_str(&guard(steps));
        if fused_bound {
            finish.push_str(&checks);
        } else {
            write!(init, "let bound=magnitude(xs);{checks}").unwrap();
        }
        let mut result = body.to_string();
        if let Some((id, k, desc)) = rank {
            let (limit, cmp) = if desc {
                ("i64::MIN", "_mm512_cmpgt_epi64_mask")
            } else {
                ("i64::MAX", "_mm512_cmplt_epi64_mask")
            };
            let end = k - 1;
            if prefix && k <= 8 {
                // Keep k candidates per lane. Every omitted item has at
                // least k no-worse peers in its lane, so is safe to discard.
                let (better, worse) = if desc {
                    ("_mm512_max_epi64", "_mm512_min_epi64")
                } else {
                    ("_mm512_min_epi64", "_mm512_max_epi64")
                };
                write!(init,"let sentinel=_mm512_set1_epi64({limit});let mut lanes=[sentinel;{k}];let mut count=0usize;").unwrap();
                write!(work,"let keep={active};count+=keep.count_ones() as usize;let mut v=_mm512_mask_mov_epi64(sentinel,keep,x);for slot in &mut lanes{{let old=*slot;*slot={better}(v,old);v={worse}(v,old);}}").unwrap();
                write!(finish,"if count<{k}{{return None}}let v{id}=select::<{k},{desc}>(lanes.into_iter().flat_map(|x|unsafe{{std::mem::transmute::<__m512i,[i64;8]>(x)}}))?;").unwrap();
            } else {
                write!(init, "let mut best=[{limit};{k}];let mut count=0usize;").unwrap();
                write!(
                    work,
                    r#"
                let keep={active};count+=keep.count_ones() as usize;
                let mut hits=keep & {cmp}(x,_mm512_set1_epi64(best[{end}]));
                if hits!=0{{
                    let a:[i64;8]=unsafe{{std::mem::transmute(x)}};
                    while hits!=0{{
                        let v=a[hits.trailing_zeros() as usize];hits&=hits-1;
                        if if {desc}{{v>best[{end}]}}else{{v<best[{end}]}}{{
                            let at=best.partition_point(|&w|if {desc}{{w>v}}else{{w<v}});
                            best.copy_within(at..{end},at+1);best[at]=v;
                        }}
                    }}
                }}"#
                )
                .unwrap();
                write!(finish, "if count<{k}{{return None}}let v{id}=best;").unwrap();
            }
            result = body.lines().skip(1).collect();
        } else if signs {
            let signed = steps.len() == 1;
            init.push_str("let mut up=0i64;let mut down=0i64;");
            if signed && powers.iter().any(|p| p % 2 == 1) {
                work.push_str("up+=_mm512_cmpgt_epi64_mask(x,zero).count_ones() as i64;down+=_mm512_movepi64_mask(x).count_ones() as i64;");
            } else {
                work.push_str("up+=_mm512_cmpneq_epi64_mask(x,zero).count_ones() as i64;");
            }
            finish.push_str("let s0=nout as i64;let n=nout as u128;");
            for &p in powers.iter().filter(|&&p| p > 0) {
                writeln!(
                    finish,
                    "let s{p}=up{}down;",
                    if signed && p % 2 == 1 { "-" } else { "+" }
                )
                .unwrap();
            }
        } else {
            init.push_str("let mut s0=0i64;");
            write!(
                work,
                "s0+=({active}).count_ones() as i64;let x=_mm512_maskz_mov_epi64(mask,x);"
            )
            .unwrap();
            for &p in powers.iter().filter(|&&p| p > 0) {
                write!(init, "let mut z{p}=zero;").unwrap();
                let v = match p {
                    1 => "x",
                    2 => "_mm512_mullo_epi64(x,x)",
                    3 => "_mm512_mullo_epi64(x,_mm512_mullo_epi64(x,x))",
                    _ => "{let y=_mm512_mullo_epi64(x,x);_mm512_mullo_epi64(y,y)}",
                };
                write!(work, "z{p}=_mm512_add_epi64(z{p},{v});").unwrap();
                write!(finish, "let s{p}=_mm512_reduce_add_epi64(z{p});").unwrap();
            }
            finish.push_str("let n=s0 as u128;");
        }
        let fmt = self.output_format();
        let cutoff = if prefix { 128 } else { 64 };
        // The complete tiles have no mask or per-load tail branch. nout
        // subtracts every lag and w-1, so even the furthest read fits.
        let mut full_value = value.replace("load(xs,", "full(xs,");
        let mut full_work = work.replace("load(xs,", "full(xs,");
        let mut end = "let end=nout/8*8;".to_string();
        if align {
            full_value = shifted(steps, "i", 0, true)?;
            end = "let end=(xs.len()-8)/8*8;let mut last=full(xs,0);".into();
            full_work = full_work.replace("full(xs,i)", "first");
            full_value = format!("{{let next=full(xs,i+8);last=next;{full_value}}}");
        }
        let prologue = if align { "let first=last;" } else { "" };
        let code = format!(
            r#"
        #[cfg(target_arch="x86_64")]
        if xs.len()>={cutoff} && is_x86_feature_detected!("avx512f") && is_x86_feature_detected!("avx512dq"){{
            #[allow(unused_assignments)]
            #[target_feature(enable="avx512f,avx512dq")]
            fn run(xs:&[i64])->Option<String>{{
                use std::arch::x86_64::*;
                #[target_feature(enable="avx512f")]
                fn full(xs:&[i64],i:usize)->__m512i{{
                    debug_assert!(xs.len()-i>=8);
                    unsafe{{_mm512_loadu_si512(xs.as_ptr().add(i).cast())}}
                }}
                #[target_feature(enable="avx512f")]
                fn load(xs:&[i64],i:usize)->__m512i{{
                    let tail=&xs[i..];
                    if tail.len()>=8{{unsafe{{_mm512_loadu_si512(tail.as_ptr().cast())}}}}
                    else{{unsafe{{_mm512_maskz_loadu_epi64(((1u16<<tail.len())-1) as u8,tail.as_ptr())}}}}
                }}
                #[allow(unused_macros)]
                macro_rules! for_step{{($v:ident,$s:literal,$m:literal)=>{{$v=_mm512_add_epi64($v,_mm512_maskz_alignr_epi64::<$s>($m,$v,$v))}}}}
                let zero=_mm512_setzero_si512();let one=_mm512_set1_epi64(1);let minus=_mm512_set1_epi64(-1);
                let nout={size};
                {init}
                {end}
                for i in (0..end).step_by(8){{
                    let mask=255u8;
                    {prologue}
                    let x={full_value};
                    {full_work}
                }}
                for i in (end..nout).step_by(8){{
                    let mask=((1u16<<(nout-i).min(8))-1) as u8;
                    let x={value};
                    {work}
                }}
                {finish}
                {result}
                Some(format!({fmt:?}))
            }}
            return unsafe{{run(xs)}};
        }}
        "#
        );
        Some((code, !signs))
    }
}
