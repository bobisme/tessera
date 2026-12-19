//! Repeated full-batch updates on a tiny, deterministic regression problem.
use tessera::composite::Program;

fn main() -> Result<(), String> {
    let step = Program::parse(include_str!("attention-step.tes"))?;
    let dims = "b=1,t=3,m=4,h=2,d=2";
    // Activations (12), four projections (4 × 16), gain and bias
    // (2 × 4), and fixed targets (12), in signature order.
    let mut xs = (0..96)
        .map(|i| ((i * 37 + 9) % 83) as f64 / 64. - 0.55)
        .collect::<Vec<_>>();
    for i in 0..=100 {
        let fields = step.real_outputs(&xs, dims)?;
        if matches!(i, 0 | 1 | 10 | 100) {
            println!("{i:3} updates: loss {:.9}", fields[0].values[0]);
        }
        if i < 100 {
            let mut at = 12;
            for field in &fields[1..] {
                let end = at + field.values.len();
                xs[at..end].copy_from_slice(&field.values);
                at = end;
            }
            assert_eq!(at, 84);
        }
    }
    Ok(())
}
