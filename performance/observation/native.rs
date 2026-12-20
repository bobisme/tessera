type Trial = (
    &'static str,
    fn(&[i64]) -> Option<String>,
    fn(&[i64]) -> String,
);

fn main() {
    let fixtures: Vec<_> = TRIALS
        .iter()
        .map(|(name, _, _)| input(name, 12_288))
        .collect();
    serve(|name, fixture, mode, timed| {
        assert_eq!(mode, "off");
        let i = TRIALS.iter().position(|trial| trial.0 == name).unwrap();
        let (_, native, rust) = TRIALS[i];
        let xs = match fixture {
            "frozen" => &fixtures[i][..4096],
            "unseen" => &fixtures[i][8192..],
            _ => panic!("unknown native fixture"),
        };
        if !timed {
            assert_eq!(native(&xs[..512]).unwrap(), rust(&xs[..512]), "{name}");
            let value = native(xs).unwrap();
            assert_eq!(value, rust(xs), "{name}");
            return value;
        }
        let (ns, calls) = batch(
            || {
                drop(black_box(native(black_box(xs)).unwrap()));
            },
            true,
        );
        format!("{ns}\t{calls}\t0\t0\t0")
    });
}
