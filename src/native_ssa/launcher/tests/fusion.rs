use super::*;

struct Row {
    input: &'static str,
    dims: &'static str,
    ordered_staging: usize,
    fused_staging: usize,
}

pub(super) fn applications_match_ordered(root: &Path, launcher: &Path, helper: Option<&Helper>) {
    let stock = env::var_os("TESSERA_STOCK_EXE");
    let examples: &[(&str, usize, &[Row])] = &[
        (
            "main(x,k) : Vec Int n × Int → Int ← sum ((x + k) * k)\n",
            1,
            &[
                row("1 2 3 2", "", 2, 0),
                row("1", "", 0, 0),
                // Late add outranks an earlier multiply overflow.
                row("4611686018427387904 9223372036854775807 2", "", 1, 0),
                // Late add outranks an earlier reduction overflow.
                row("9223372036854775806 1 9223372036854775807 1", "", 1, 0),
                row("1 4611686018427387904 2", "", 2, 0),
                row("9223372036854775806 0 1", "", 2, 0),
            ],
        ),
        (
            "main(x,k) : Vec Int n × Int → Vec Int n ← (x + k) * k\n",
            1,
            &[
                row("1 2 3 2", "", 2, 1),
                row("0 9223372036854775807 1", "", 1, 1),
            ],
        ),
        (
            "main(x,y) : Vec F32 n × Vec F32 m → F32 ← sum ((x + y) * y)\n",
            1,
            &[
                row("1.25 3 2 4", "n=2,m=2", 2, 0),
                row("3.4e38 3.4e38 2 3.4e38", "n=2,m=2", 1, 0),
                row("NaN 1 2 3", "n=2,m=2", 0, 0),
                row("1 2 3", "n=2,m=1", 2, 2),
                row("1 2 3 4 5", "n=2,m=3", 0, 0),
            ],
        ),
        (
            "main(x,y) : Vec Int n × Vec Int m → Int ← sum ((x * x) + y)\n",
            1,
            &[
                // A later broadcast mismatch must not mask x*x overflow.
                row("1 9223372036854775807 2 3 4", "n=2,m=3", 1, 1),
                row("1 2 2 3 4", "n=2,m=3", 1, 1),
            ],
        ),
        (
            "main(x,k) : Vec Real n × Real → Real ← sum ((x * k) + k)\n",
            1,
            &[row("1e16 -1e16 1 1", "", 2, 0), row("-0 0", "", 2, 0)],
        ),
        (
            "main(x,k) : Matrix Int m n × Int → Matrix Int m n ← (x + k) * k\n",
            1,
            &[row("1 2 3 4 2", "m=2,n=2", 2, 1), row("2", "m=2,n=0", 0, 0)],
        ),
        (
            "main(x,y,k) : Matrix Int m d × Matrix Int d n × Int → Int ← sum (((x @ y) + k) * k)\n",
            1,
            &[
                row("1 2 3", "m=1,d=1,n=1", 3, 1),
                // A failed matrix stage never reaches the fused region.
                row("9223372036854775807 2 1", "m=1,d=1,n=1", 1, 1),
            ],
        ),
        (
            "main(x,k) : Vec Int n × Int → Int ←\n  a ← x + k\n  total ← sum (a * k)\n  total + sum a\n",
            1,
            &[row("1 2 3 2", "", 2, 1)],
        ),
        (
            "main(xs) ← xs → positive → sum\n",
            0,
            &[row("-1 2 3", "", 1, 1)],
        ),
    ];
    for (index, (source, regions, rows)) in examples.iter().enumerate() {
        let fixture = root.join(format!("fusion-{index}"));
        fs::create_dir(&fixture).unwrap();
        let entry = fixture.join("main.tes");
        fs::write(&entry, source).unwrap();
        let linked = Project::load(&entry).unwrap().link().unwrap();
        linked
            .with_native_launcher(true, false, |module, launcher, _| {
                let decoded = array_wire::Array::decode(&launcher.bytes).unwrap();
                assert_eq!(
                    decoded.fusions.len(),
                    *regions,
                    "{source}\n{}",
                    module.dump(None)
                );
            })
            .unwrap();
        let build = |fuse: bool| {
            let dir = fixture.join(if fuse { "fused" } else { "ordered" });
            fs::create_dir(&dir).unwrap();
            application(&dir, launcher, &linked, helper, fuse)
        };
        let ordered = build(false);
        let fused = build(true);
        for (ordered, fused) in ordered.iter().zip(fused) {
            for row in *rows {
                let configure = |command: &mut Command| {
                    command.arg("--json");
                    if !row.dims.is_empty() {
                        command.args(["--dims", row.dims]);
                    }
                };
                let run = |executable: &Path, expected_staging| {
                    let mut command = Command::new(executable);
                    configure(&mut command);
                    command.env("TESSERA_TEST_ARRAY_ALLOCATIONS", "1");
                    let mut run = invoke(&mut command, row.input.as_bytes());
                    let stderr = std::str::from_utf8(&run.stderr).unwrap();
                    assert_eq!(
                        stderr
                            .lines()
                            .filter(|line| line.starts_with("array staging: "))
                            .count(),
                        expected_staging,
                        "{source} {row_input:?} {executable:?}: {stderr}",
                        row_input = row.input,
                    );
                    run.stderr = stderr
                        .split_inclusive('\n')
                        .filter(|line| !line.starts_with("array staging: "))
                        .collect::<String>()
                        .into_bytes();
                    run
                };
                let reference = run(ordered, row.ordered_staging);
                let actual = run(&fused, row.fused_staging);
                assert_same(source, row, &actual, &reference);
                if let Some(stock) = &stock {
                    let mut oracle = Command::new(stock);
                    oracle.arg("run").arg(&entry);
                    configure(&mut oracle);
                    let stock = invoke(&mut oracle, row.input.as_bytes());
                    assert_same(source, row, &actual, &stock);
                }
            }
        }
    }
}

const fn row(
    input: &'static str,
    dims: &'static str,
    ordered_staging: usize,
    fused_staging: usize,
) -> Row {
    Row {
        input,
        dims,
        ordered_staging,
        fused_staging,
    }
}

fn assert_same(source: &str, row: &Row, actual: &Output, expected: &Output) {
    assert!(
        actual.status == expected.status
            && actual.stdout == expected.stdout
            && actual.stderr == expected.stderr,
        "{source}\n{:?} {}\nactual: {actual:?}\nexpected: {expected:?}",
        row.input,
        row.dims,
    );
    if !actual.status.success() {
        assert!(actual.stdout.is_empty());
    }
}
