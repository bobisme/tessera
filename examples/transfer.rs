//! cargo run --release --example transfer
use tessera::composite::{CircuitLibrary, Program};

fn main() -> Result<(), String> {
    let mut library = CircuitLibrary::default();
    let training = Program::parse_with_circuits(include_str!("overlap.tes"), &mut library, 2048)?;
    println!("{}", training.explain());
    let saved = library.save();
    println!("Learned factors: {saved}");
    let xs: Vec<_> = (0..137).map(|i| i * 37 % 73 - 36).collect();
    let mut reused = vec![];
    let mut added = vec![];
    for width in 1..=32 {
        // Each target starts from just the original library. The programs
        // have triangular or trapezoidal impulse responses for width > 1.
        let source = format!("f(x) ←\n  a ← x → windowSum(8) → windowSum {width}\n  a + a");
        let cold = Program::parse_with_circuits(&source, &mut CircuitLibrary::default(), 0)?;
        let warm = Program::parse_with_circuits(&source, &mut CircuitLibrary::load(&saved)?, 0)?;
        for input in [&xs[..], &[], &[i64::MAX; 64]] {
            assert_eq!(warm.run(input), cold.reference(input), "{source}");
        }
        if warm.explain().contains("reused and rechecked") {
            reused.push(width);
            if !cold.explain().contains("Shift circuit") {
                added.push(width);
            }
        }
    }
    println!("Reused widths: {reused:?}\nNew circuits at zero search budget: {added:?}");
    Ok(())
}
