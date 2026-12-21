//! Sparse height-four orders with growing outer layers or internal twin groups.
use tessera::bounds::{BoundsPlan, Difference, QuestionBook, Slot::*};

fn main() -> Result<(), String> {
    let book = QuestionBook::default();
    for k in [2, 32, 2048] {
        let n = 2 * k + 4;
        let rule = |from, to| Difference {
            from,
            to,
            min: 0,
            max: 1,
        };
        let mut rules: Vec<_> = (0..n).map(|i| rule(Input(0), Output(i))).collect();
        for i in 0..k {
            rules.push(rule(Output(i), Output(k + i % 2)));
            rules.push(rule(Output(k + 2 + i % 2), Output(k + 4 + i)));
        }
        for (i, j) in [(0, 2), (0, 3), (1, 3)] {
            rules.push(rule(Output(k + i), Output(k + j)));
        }
        let p = BoundsPlan::compile(1, n, &rules)?;
        let set = p
            .weighted_repair(&[0], &[])?
            .optima(&p, &[0], &[])?
            .ok_or("no schedule")?;
        assert!(book.anchored(&set, 0)?.is_none());
        assert!(book.middle_first(&set, 0)?.is_none());
        let plan = book
            .internal(&set, 0, 128)?
            .ok_or("exceeded state budget")?;
        plan.verify(&set, 0)?;
        if k == 2 {
            let exact = book.recursive(&set, 0, 10000)?.ok_or("no exact tree")?;
            assert_eq!(exact.depth(), plan.depth());
        }
        println!(
            "{n} readings, {} states, {} questions, first output {}.",
            plan.states(),
            plan.depth(),
            plan.next(&[])?.ok_or("missing pivot")?.0
        );
    }
    println!("Growing the internal groups:");
    for k in [2, 32, 2048] {
        let n = 2 * k + 5;
        let rule = |from, to| Difference {
            from,
            to,
            min: 0,
            max: 1,
        };
        let mut rules: Vec<_> = (0..n).map(|i| rule(Input(0), Output(i))).collect();
        let (c, d) = (n - 3, n - 2);
        for i in 2..2 + k {
            for (a, b) in [(0, i), (1, i + k), (i, c), (i, d), (i + k, d)] {
                rules.push(rule(Output(a), Output(b)));
            }
        }
        for i in [c, d] {
            rules.push(rule(Output(i), Output(n - 1)));
        }
        let p = BoundsPlan::compile(1, n, &rules)?;
        let set = p
            .weighted_repair(&[0], &[])?
            .optima(&p, &[0], &[])?
            .ok_or("no schedule")?;
        assert!(book.anchored(&set, 0)?.is_none());
        let plan = book
            .internal(&set, 0, 81)?
            .ok_or("exceeded four-group bound")?;
        plan.verify(&set, 0)?;
        if k == 2 {
            let exact = book.recursive(&set, 0, 10000)?.ok_or("no exact tree")?;
            assert_eq!(exact.depth(), plan.depth());
        }
        println!(
            "{n} readings, {} internal, {} groups, {} states, {} questions.",
            n - 3,
            plan.pivot_groups().len(),
            plan.states(),
            plan.depth()
        );
    }
    println!("Swapping entire branches:");
    for k in [2, 8, 64] {
        let n = 2 * k + 2;
        let rule = |from, to| Difference {
            from,
            to,
            min: 0,
            max: 1,
        };
        let mut rules: Vec<_> = (0..n).map(|i| rule(Input(0), Output(i))).collect();
        for i in 0..k {
            rules.push(rule(Output(i), Output(k + i)));
            rules.push(rule(Output(k + i), Output(2 * k)));
        }
        rules.push(rule(Output(2 * k), Output(2 * k + 1)));
        let p = BoundsPlan::compile(1, n, &rules)?;
        let set = p
            .weighted_repair(&[0], &[])?
            .optima(&p, &[0], &[])?
            .ok_or("no schedule")?;
        let plan = book
            .internal(&set, 0, 3 * k)?
            .ok_or("exceeded branch bound")?;
        plan.verify(&set, 0)?;
        // Following only low answers from the private branches, the
        // old search would already encounter all nonempty subsets.
        println!(
            "{k} branches: {} nonempty subsets, {} checked states, {} questions.",
            (1u128 << k) - 1,
            plan.states(),
            plan.depth()
        );
    }
    println!("Symmetries around a ring:");
    for k in [3, 64, 2048] {
        let n = 2 * k + 2;
        let rule = |from, to| Difference {
            from,
            to,
            min: 0,
            max: 1,
        };
        let mut rules: Vec<_> = (0..n).map(|i| rule(Input(0), Output(i))).collect();
        for i in 0..k {
            for (a, b) in [
                (0, i + 1),
                (i + 1, k + i + 1),
                (i + 1, k + 1 + (i + 1) % k),
                (k + i + 1, n - 1),
            ] {
                rules.push(rule(Output(a), Output(b)));
            }
        }
        let p = BoundsPlan::compile(1, n, &rules)?;
        let set = p
            .weighted_repair(&[0], &[])?
            .optima(&p, &[0], &[])?
            .ok_or("no schedule")?;
        let plan = book.internal(&set, 0, 3)?.ok_or("ring symmetry missed")?;
        plan.verify(&set, 0)?;
        assert_eq!(plan.depth(), 2 * k);
        println!(
            "{n} readings, pivot groups: {}, {} states, {} questions.",
            plan.pivot_groups().len(),
            plan.states(),
            plan.depth()
        );
    }
    println!("Reusing chain intervals:");
    for n in [15, 31, 63] {
        let rule = |from, to| Difference {
            from,
            to,
            min: 0,
            max: 1,
        };
        let mut rules: Vec<_> = (0..n).map(|i| rule(Input(0), Output(i))).collect();
        rules.extend((1..n).map(|i| rule(Output(i - 1), Output(i))));
        let p = BoundsPlan::compile(1, n, &rules)?;
        let set = p
            .weighted_repair(&[0], &[])?
            .optima(&p, &[0], &[])?
            .ok_or("no schedule")?;
        let plan = book
            .internal(&set, 0, n - 1)?
            .ok_or("interval budget exceeded")?;
        plan.verify(&set, 0)?;
        assert_eq!(
            plan.depth(),
            book.by_width(&set, 0)?.ok_or("expected chain")?.depth()
        );
        println!(
            "{n} readings: {} solved, {} reused, {} questions.",
            plan.states(),
            plan.reused(),
            plan.depth()
        );
    }
    println!("Separating independent chains:");
    let controls = [(2, 1), (4, 1), (8, 1), (2, 3), (4, 3), (8, 3)].map(|(k, s)| (k, 4, s));
    let sweep = (4..=7).flat_map(|len| (0..len).map(move |slot| (3, len, slot)));
    let extra = [2, 4]
        .into_iter()
        .flat_map(|k| (5..=7).flat_map(move |len| (0..len).map(move |s| (k, len, s))));
    for (k, len, slot) in controls.into_iter().chain(sweep).chain(extra) {
        let n = len * k + 1;
        let rule = |from, to| Difference {
            from,
            to,
            min: 0,
            max: 1,
        };
        let mut rules: Vec<_> = (0..n).map(|i| rule(Input(0), Output(i))).collect();
        for i in (1..n).step_by(len) {
            for (a, b) in std::iter::once((0, i + slot)).chain((i..i + len - 1).map(|j| (j, j + 1)))
            {
                rules.push(rule(Output(a), Output(b)));
            }
        }
        let p = BoundsPlan::compile(1, n, &rules)?;
        let set = p
            .weighted_repair(&[0], &[])?
            .optima(&p, &[0], &[])?
            .ok_or("no schedule")?;
        let plan = book
            .factored(&set, 0, 10000)?
            .ok_or("component budget exceeded")?;
        plan.verify(&set, 0)?;
        let joint = book
            .internal(&set, 0, 10000)?
            .ok_or("joint budget exceeded")?;
        joint.verify(&set, 0)?;
        assert_eq!(plan.depth(), joint.depth());
        let auto = book
            .automatic(&set, 0, 10000)?
            .ok_or("automatic budget exceeded")?;
        auto.verify(&set, 0)?;
        assert_eq!(auto.depth(), joint.depth());
        // Regression check for this family only.
        assert_eq!(auto.states(), joint.states().min(plan.states()));
        println!(
            "{k} chains of {len}, link to reading {}: {} joint solves, {} factored including {} products, {} reuses, {} automatic solves, {} questions.",
            slot + 1,
            joint.states(),
            plan.states(),
            plan.products(),
            plan.reused(),
            auto.states(),
            plan.depth()
        );
    }
    Ok(())
}
