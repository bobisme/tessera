//! Vector layout stages: metadata, and emitted executables against the
//! interpreter.
use super::*;
use array_wire::{Action, Array, Cells, Check, Extent};

fn linked(dir: &Path, name: &str, source: &str) -> crate::modules::Linked {
    let entry = dir.join(name);
    fs::write(&entry, source).unwrap();
    Project::load(&entry).unwrap().link().unwrap()
}

#[test]
fn emitted_vector_layouts_match_the_interpreter() {
    let dir = tempfile::tempdir().unwrap();
    let helper = Helper::for_tests();
    if helper.is_none() && !cfg!(feature = "native-cranelift") {
        return;
    }
    let launcher = distribution_launcher(dir.path());
    // The multiplier's inverse sends these keys to one hash bucket.
    let clash = 0xf1de_83e1_9937_733du64 as i64;
    let crowded: Vec<_> = (1..200).map(|i| clash.wrapping_mul(i)).collect();
    let inputs: Vec<Vec<i64>> = vec![
        vec![],
        vec![0],
        vec![7],
        vec![3, 1, 3, 2, 1, 3, -4, -4],
        vec![5; 9],
        (-20..20).rev().collect(),
        vec![i64::MAX, 1, 2, 3],
        vec![1, 2, i64::MIN, 3],
        vec![i64::MIN, i64::MAX, 0, i64::MIN],
        vec![1 << 62, 1 << 62, -(1 << 62), 1],
        // Each square fits, but not the sum of four.
        vec![1 << 31; 4],
        vec![0, 255],
        vec![255, 256],
        crowded,
    ];
    let mut failures = std::collections::BTreeSet::new();
    for (name, source) in [
        (
            "ranks.tes",
            "main(x) ←\n  c ← x → frequencies\n  ⟨c: c ∥ top: c → keysByCount(desc) ∥ rare: c → keysByCount(asc)\n   \
             low: x → sort → take(1) ∥ high: x → sort → reverse → take(1) ∥ all: x → sort → reverse⟩\n",
        ),
        (
            "stages.tes",
            "main(x) ←\n  ⟨w: x → windowSum(3) ∥ l: x → lagDiff(2) ∥ g: x → sign⟩\n",
        ),
        // Kernels must read a view of the input, not its whole root.
        (
            "views.tes",
            "main(x) ←\n  y ← x → take(3)\n  ⟨s: y → sort ∥ w: y → windowSum(2) ∥ c: y → frequencies ∥ q: y ÷ length(y)⟩\n",
        ),
        ("energy.tes", "main(x) ← ∑i x[i]²\n"),
        ("rows.tes", "main(x) ← x → rowSum(4)\n"),
        ("scan.tes", "main(x) ← x → scanSum\n"),
        (
            "reals.tes",
            "main(x) ←\n  m ← sum(x) ÷ length(x)\n  y ← map(toF64, x)\n  ⟨m: m ∥ d: y - m ∥ e: sum((y - m)²) ∥ q: x ÷ (x → reverse) ∥ t: toF64(sum(x)) + m⟩\n",
        ),
        ("pairs.tes", "main(x) ← ∑i,j (x[i] - x[j])² × x[i]\n"),
        ("distance.tes", "main(x) ← ∑i,j (x[i] - x[j])²\n"),
        ("size.tes", "main(x) ← (x → abs → product) + ∑i x[i]²\n"),
        (
            "byte.tes",
            "main(x: Vec Int[0..255] n) → Vec Int n ← x → reverse\n",
        ),
    ] {
        let linked = linked(dir.path(), name, source);
        let reference = linked.composite_program().unwrap();
        for executable in application(dir.path(), &launcher, &linked, helper.as_ref(), false) {
            for xs in &inputs {
                let text: Vec<_> = xs.iter().map(ToString::to_string).collect();
                let mut command = Command::new(&executable);
                command.arg("--json");
                let output = invoke(&mut command, text.join(" ").as_bytes());
                let limited = String::from_utf8_lossy(&output.stderr)
                    .contains(crate::composite::beyond::INT_LIMIT);
                // The reference goes on where the build stops at its limit, and
                // can fail at a later step.
                if limited {
                    assert!(
                        xs.iter().any(|x| x.unsigned_abs() > 1 << 20),
                        "{name} {xs:?}"
                    );
                    assert_eq!(output.status.code(), Some(1), "{name} {xs:?}: {output:?}");
                    assert!(output.stdout.is_empty());
                    let failure: serde_json::Value =
                        serde_json::from_slice(&output.stderr).unwrap();
                    assert_eq!(failure["class"], "resource_limit");
                    failures.insert((name, failure["operation"].as_str().unwrap().into()));
                    continue;
                }
                match reference.run_with_failure(xs, false) {
                    Ok(expected) => {
                        assert!(output.status.success(), "{name} {xs:?}: {output:?}");
                        assert_eq!(
                            String::from_utf8(output.stdout).unwrap(),
                            format!("{expected}\n"),
                            "{name} {xs:?}"
                        );
                    }
                    Err(expected) => {
                        assert_eq!(output.status.code(), Some(1), "{name} {xs:?}: {output:?}");
                        assert!(output.stdout.is_empty());
                        let actual: serde_json::Value =
                            serde_json::from_slice(&output.stderr).unwrap();
                        let expected = linked.execution_failure(expected);
                        assert_eq!(actual, serde_json::to_value(&expected).unwrap(), "{name}");
                        failures.insert((name, expected.operation.unwrap()));
                    }
                }
            }
        }
    }
    let failed = |name| failures.iter().filter(|(at, _)| *at == name).count();
    assert!(failed("stages.tes") >= 2, "{failures:?}");
    for name in [
        "ranks.tes",
        "views.tes",
        "energy.tes",
        "rows.tes",
        "scan.tes",
        "reals.tes",
        "pairs.tes",
        "size.tes",
        "byte.tes",
    ] {
        assert!(failed(name) >= 1, "{name}: {failures:?}");
    }
}

/// In a nested result, the interpreter computes the sum of squared differences
/// in one pass, with failures of its own (bn-1tzur). Which one comes first
/// depends on the order of the items.
#[test]
fn nested_pair_distances_match_the_interpreter() {
    let dir = tempfile::tempdir().unwrap();
    let helper = Helper::for_tests();
    if helper.is_none() && !cfg!(feature = "native-cranelift") {
        return;
    }
    let launcher = distribution_launcher(dir.path());
    // The largest number whose square fits, and one more.
    let (fits, above) = (3_037_000_499, 3_037_000_500);
    let inputs = [
        vec![],
        vec![i64::MIN],
        vec![1, 5, 9],
        vec![i64::MAX; 5],
        vec![i64::MIN, i64::MIN + 2, i64::MIN + 9],
        vec![0, 1, i64::MIN],
        vec![1, i64::MIN, above],
        vec![1, above + 1, i64::MIN],
        vec![0, above],
        vec![0, fits],
        vec![0, fits, fits],
        // The energy fits, and the whole sum is 2^63 and 2^63 - 2^33 + 2.
        vec![0, 1 << 31],
        vec![0, (1 << 31) - 1],
        vec![7 << 28, 0, 5 << 28, 1, 2, 3],
    ];
    let mut messages = std::collections::BTreeMap::<_, usize>::new();
    for (name, source) in [
        (
            "one.tes",
            "main(x: Vec I64 n) → ⟨a: ⟨d: I64⟩⟩ ← ⟨a: ⟨d: ∑i,j (x[i] - x[j])²⟩⟩\n",
        ),
        (
            "more.tes",
            "main(x: Vec I64 n) → ⟨a: ⟨r: Vec I64 n ∥ d: I64⟩ ∥ n: Int⟩ ← ⟨a: ⟨r: x → reverse ∥ d: ∑i,j (x[i] - x[j])²⟩ ∥ n: length(x)⟩\n",
        ),
    ] {
        let linked = linked(dir.path(), name, source);
        let reference = linked.composite_program().unwrap();
        for executable in application(dir.path(), &launcher, &linked, helper.as_ref(), false) {
            for xs in &inputs {
                let text: Vec<_> = xs.iter().map(ToString::to_string).collect();
                let mut command = Command::new(&executable);
                command.arg("--json");
                let output = invoke(&mut command, text.join(" ").as_bytes());
                let at = format!("{name} {xs:?}: {output:?}");
                match reference.run_with_failure(xs, false) {
                    Ok(expected) => {
                        assert!(output.status.success(), "{at}");
                        assert_eq!(output.stdout, format!("{expected}\n").as_bytes(), "{at}");
                    }
                    Err(expected) => {
                        assert_eq!(output.status.code(), Some(1), "{at}");
                        let actual: serde_json::Value =
                            serde_json::from_slice(&output.stderr).unwrap();
                        let expected = linked.execution_failure(expected);
                        assert_eq!(actual, serde_json::to_value(&expected).unwrap(), "{at}");
                        *messages.entry(expected.message).or_default() += 1;
                    }
                }
            }
        }
    }
    for part in [
        "difference overflow",
        "energy overflow",
        "distance overflow",
    ] {
        assert!(messages.keys().any(|it| it.contains(part)), "{messages:?}");
    }
}

/// Both sides of every rule in the ordering kernels: ordered input, one step
/// out of order at either end, each radix digit's span, and the prefix length
/// at which the heap gives way to the radix sort.
fn orderings() -> Vec<Vec<i64>> {
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state as i64
    };
    let mut inputs = vec![];
    for n in [0, 1, 2, 3, 63, 64, 65, 95, 96, 97, 2047, 2048, 2049] {
        let mut wide: Vec<_> = (0..n).map(|_| next()).collect();
        inputs.push(wide.clone());
        inputs.push(wide.iter().map(|x| x.rem_euclid(5) - 2).collect());
        inputs.push(vec![7; n]);
        wide.sort_unstable();
        inputs.push(wide.clone());
        inputs.push(wide.iter().rev().copied().collect());
        if n > 1 {
            let mut late = wide.clone();
            late.swap(n - 2, n - 1);
            inputs.push(late);
            wide.reverse();
            wide.swap(0, 1);
            inputs.push(wide);
        }
    }
    for bit in [10, 11, 12, 22, 33, 44, 55, 62, 63, 64] {
        for lo in [i64::MIN, -5] {
            for step in -1..=1 {
                let span = (1i128 << bit) + step;
                let hi = (i128::from(lo) + span).min(i128::from(i64::MAX)) as i64;
                let width = i128::from(hi) - i128::from(lo) + 1;
                let mut cells = vec![hi, lo];
                cells.extend(
                    (0..40).map(|_| (i128::from(lo) + i128::from(next()).rem_euclid(width)) as i64),
                );
                cells.extend([lo, hi, hi - 1]);
                inputs.push(cells);
            }
        }
    }
    inputs
}

#[test]
fn ordering_kernels_match_the_interpreter_around_every_boundary() {
    let dir = tempfile::tempdir().unwrap();
    let helper = Helper::for_tests();
    if helper.is_none() && !cfg!(feature = "native-cranelift") {
        return;
    }
    let launcher = distribution_launcher(dir.path());
    let inputs = orderings();
    for (name, body) in [
        ("sort.tes", ": Vec Int n → Vec Int n ← x → sort"),
        ("low.tes", ": Vec Int n → Vec Int 2 ← x → sort → take 2"),
        (
            "high.tes",
            ": Vec Int n → Vec Int 2 ← x → sort → reverse → take 2",
        ),
        // No signature can name the number of distinct keys.
        ("desc.tes", "← x → frequencies → keysByCount(desc)"),
        ("asc.tes", "← x → frequencies → keysByCount(asc)"),
        (
            "rare.tes",
            ": Vec Int n → Vec Int 2 ← x → frequencies → keysByCount(asc) → take 2",
        ),
    ] {
        let source = format!("main(x) {body}\n");
        let linked = linked(dir.path(), name, &source);
        let reference = linked.composite_program().unwrap();
        for executable in application(dir.path(), &launcher, &linked, helper.as_ref(), false) {
            for xs in &inputs {
                let text: Vec<_> = xs.iter().map(ToString::to_string).collect();
                let mut command = Command::new(&executable);
                command.arg("--json");
                let output = invoke(&mut command, text.join(" ").as_bytes());
                let head = &xs[..xs.len().min(8)];
                match reference.run_with_failure(xs, false) {
                    Ok(expected) => assert!(
                        output.status.success()
                            && output.stdout == format!("{expected}\n").as_bytes(),
                        "{name} {} cells {head:?}: {output:?}",
                        xs.len()
                    ),
                    Err(_) => assert_eq!(output.status.code(), Some(1), "{name} {head:?}"),
                }
            }
        }
    }
}

#[test]
fn only_a_sole_take_bounds_an_ordering_stage() {
    let dir = tempfile::tempdir().unwrap();
    for (source, expected) in [
        ("x → sort → take 3", Some(3)),
        ("x → sort → reverse → take 3", Some(3)),
        ("x → frequencies → keysByCount(asc) → take 2", Some(2)),
        ("x → sort", None),
        ("x → sort → reverse", None),
        ("(x → sort → take 3) + (x → sort → reverse → sum)", Some(3)),
    ] {
        let linked = linked(dir.path(), "main.tes", &format!("main(x) ← {source}\n"));
        linked
            .with_native_array_launcher(|_, launcher| {
                let program = Array::decode(&launcher.bytes).unwrap();
                let limit = program
                    .boundaries
                    .iter()
                    .filter_map(|boundary| boundary.stage.as_ref()?.layout.as_ref())
                    .find_map(|layout| match layout.buffers[0][..] {
                        [Extent::AtMost { limit, .. }] => Some(limit),
                        _ => None,
                    });
                assert_eq!(limit, expected, "{source}");
            })
            .unwrap();
    }
    // A second reader needs every row, so nothing may be dropped.
    let shared = "main(x) ←\n  y ← x → sort\n  ⟨a: y → take(2) ∥ b: y⟩\n";
    linked(dir.path(), "main.tes", shared)
        .with_native_array_launcher(|_, launcher| {
            let program = Array::decode(&launcher.bytes).unwrap();
            let stage = program.boundaries[0].stage.as_ref().unwrap();
            let layout = stage.layout.as_ref().unwrap();
            assert_eq!(layout.buffers[0], [Extent::Axis(0, 0)]);
        })
        .unwrap();
}

#[test]
fn vector_layout_metadata_rejects_corruption() {
    let dir = tempfile::tempdir().unwrap();
    let source =
        "main(x) ←\n  c ← x → frequencies → keysByCount(desc)\n  ⟨q: x ÷ (x → rowSum(3)) ∥ c: c⟩\n";
    linked(dir.path(), "main.tes", source)
        .with_native_array_launcher(|_, launcher| {
            let bytes = &launcher.bytes;
            let program = Array::decode(bytes).unwrap();
            let layouts: Vec<_> = program
                .boundaries
                .iter()
                .filter_map(|boundary| boundary.stage.as_ref())
                .inspect(|stage| assert!(matches!(stage.action, Action::Layout)))
                .map(|stage| stage.layout.as_ref().unwrap())
                .collect();
            let [table, _, rows, quotient] = layouts.as_slice() else {
                panic!("four layout stages");
            };
            assert!(table.measured && table.cells == Cells::Counts);
            assert_eq!(quotient.cells, Cells::Real);
            assert_eq!(quotient.lanes, [1, 0]);
            assert!(matches!(quotient.checks[..], [Check::Equal(0, 3)]));
            let windows = Extent::Windows {
                slot: 0,
                width: 3,
                step: 3,
            };
            assert_eq!(rows.buffers, [vec![windows]]);
            let resolve = |n: usize| windows.resolve(&[vec![n]]);
            assert_eq!([0, 2, 3, 5, 6].map(resolve), [0, 0, 1, 1, 2].map(Some));

            let find = |pattern: &[u8]| {
                let mut found = bytes.windows(pattern.len()).enumerate();
                let at = found.find(|(_, window)| *window == pattern).unwrap().0;
                assert!(found.all(|(_, window)| window != pattern), "{pattern:?}");
                at
            };
            let three = 3u64.to_le_bytes();
            let step = find(&[&three[..], &three[..]].concat()) + 8;
            // No extents, then cells, measured, the site count and lanes.
            let counts = find(&[0, 0, 0, 0, 2, 1, 0, 0, 0, 0]) + 4;
            let real = find(&[0, 0, 0, 0, 1, 0, 2, 0, 0, 0, 1, 0]) + 4;
            for (why, at, value) in [
                ("zero step", step, 0),
                ("unknown cells", counts, 3),
                ("unknown measured flag", counts + 1, 2),
                ("rows of a rank-one buffer", real, 2),
                ("three failure indices", real + 6, 3),
                ("unknown failure indices", real + 6, 4),
                ("missing lane", real + 2, 1),
            ] {
                let mut corrupt = bytes.clone();
                corrupt[at] = value;
                assert!(Array::decode(&corrupt).is_none(), "{why}");
            }
        })
        .unwrap();
}
