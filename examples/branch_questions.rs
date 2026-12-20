//! Compare a learned question with two controls on a fork and a diamond.
use tessera::bounds::{BoundsPlan, Difference, QuestionBook, Slot::*};

fn binary(n: usize, links: &[(usize, usize)]) -> Result<BoundsPlan, String> {
    let rule = |from, to| Difference {
        from,
        to,
        min: 0,
        max: 1,
    };
    let mut rules: Vec<_> = (0..n).map(|i| rule(Input(0), Output(i))).collect();
    rules.extend(links.iter().map(|&(a, b)| rule(Output(a), Output(b))));
    BoundsPlan::compile(1, n, &rules)
}

fn main() -> Result<(), String> {
    let train = binary(3, &[(0, 1), (0, 2)])?;
    let set = train
        .weighted_repair(&[0], &[])?
        .optima(&train, &[0], &[])?
        .ok_or("empty training set")?;
    let mut learned = QuestionBook::default();
    learned.learn(&set, 64)?;
    let mut links = vec![];
    for i in [0, 3, 6] {
        links.extend([(i, i + 1), (i + 1, i + 2), (i + 2, 9)]);
    }
    for (label, plan) in [
        ("Three chains meeting at output 9", binary(10, &links)?),
        ("Diamond", binary(4, &[(0, 1), (0, 2), (1, 3), (2, 3)])?),
    ] {
        let target = plan
            .weighted_repair(&[-5], &[])?
            .optima(&plan, &[-5], &[])?
            .ok_or("empty target")?;
        println!("{label}");
        for (name, book) in [
            ("Learned", &learned),
            ("Balanced", &QuestionBook::balanced()),
            ("All pivots", &QuestionBook::all_separators()),
        ] {
            let result = book.plan(&target, 0)?;
            let (lo, hi) = result.interview.bounds();
            let detail = match &result.separators[0] {
                Some(s) => format!(
                    "ask output {}; schedules by answer: {:?}",
                    s.output, s.counts
                ),
                None => "no certificate; ordinary fallback".into(),
            };
            println!(
                "  {name:10} bounds {lo}..={hi}, checked {}: {detail}",
                result.pivots_checked
            );
        }
    }
    Ok(())
}
