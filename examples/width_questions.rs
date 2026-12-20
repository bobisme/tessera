//! Compare the same representative strategy with two ways of choosing pivots.
use tessera::bounds::{BoundsPlan, Difference, QuestionBook, Slot::*};

fn compare(widths: &[usize]) -> Result<(), String> {
    let rule = |from, to| Difference {
        from,
        to,
        min: 0,
        max: 1,
    };
    let mut rules = vec![];
    let mut start = 0;
    let mut n = 0;
    for &width in widths {
        for j in n..n + width {
            rules.push(rule(Input(0), Output(j)));
            for i in start..n {
                rules.push(rule(Output(i), Output(j)));
            }
        }
        (start, n) = (n, n + width);
    }
    let p = BoundsPlan::compile(1, n, &rules)?;
    let set = p
        .weighted_repair(&[0], &[])?
        .optima(&p, &[0], &[])?
        .ok_or("no schedules")?;
    let book = QuestionBook::default();
    let plan = book.by_width(&set, 0)?.ok_or("unsupported order")?;
    plan.verify(&set, 0)?;
    let mut midpoint = 0;
    for (cut, cost) in plan.cut_costs().into_iter().enumerate() {
        let (mut l, mut r, mut d) = (0, widths.len(), cost);
        while l < r {
            let i = l + (r - l) / 2;
            if cut <= i {
                r = i;
            } else {
                l = i + 1;
            }
            d += 1;
        }
        midpoint = midpoint.max(d);
    }
    let (i, _) = plan.next(&[])?.ok_or("no pivot")?;
    println!(
        "{} layers, {n} readings: midpoint {midpoint}, optimal {}, first output {i}.",
        widths.len(),
        plan.depth()
    );
    Ok(())
}

fn main() -> Result<(), String> {
    compare(&[4, 4, 1, 1, 1, 1, 1, 1])?;
    compare(&[1, 3, 1, 6, 2, 4, 1])?;
    let mut widths = vec![1; 4096];
    widths[..2].fill(128);
    compare(&widths)
}
