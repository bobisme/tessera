//! The example and its coverage metadata are public fixtures.
use tessera::{
    composite::Program,
    observe::{
        CapturePolicy, Classification,
        Grant::Metadata,
        Mode,
        arrays::ArrayInput,
        coverage::{ArrayCoverage, Coverage, ScalarCoverage},
    },
};

fn main() -> Result<(), String> {
    let graph = tessera::parse(include_str!("day1.tes"))?;
    let grants = CapturePolicy::new(Metadata, Metadata, Metadata, Metadata);
    let mut coverage = Coverage::new(&graph, grants, Classification::Public)?;
    for input in [vec![1, 1, 2], vec![1, 2, 3], vec![1, 2, 3, 4]] {
        let result = coverage.run_with(input, ToString::to_string);
        let report = coverage.report();
        println!(
            "{}; reached {}/{}; succeeded {}/{}",
            result.map_or_else(|error| error.to_string(), |output| output.to_string()),
            report.reached,
            report.eligible,
            report.succeeded,
            report.eligible,
        );
    }
    let scalar = Program::parse(
        "reciprocalOrZero : Real → Real\nreciprocalOrZero(x) ← if x = 0 then 0.0 else 1.0 ÷ x",
    )?;
    let mut coverage = ScalarCoverage::new(&scalar, grants, Classification::Public)?;
    for input in ["0", "2"] {
        let (output, _) = coverage.run(input).map_err(|error| error.to_string())?;
        let arms = coverage.report().branch_arms;
        println!(
            "{output}; arms taken {}/{} ({} declared)",
            arms.reached, arms.eligible, arms.raw
        );
    }
    let array = Program::parse(include_str!("matmul.tes"))?;
    let mut coverage = ArrayCoverage::new(&array, Mode::Optimized, grants, Classification::Public)?;
    coverage
        .run(ArrayInput::Int(&[]), "m=2,k=0,n=2")
        .map_err(|error| error.to_string())?;
    coverage
        .run(ArrayInput::Int(&[1; 4 + 15]), "m=4,k=1,n=15")
        .map_err(|error| error.to_string())?;
    println!(
        "{}",
        serde_json::to_string_pretty(&coverage.report()).map_err(|error| error.to_string())?
    );
    Ok(())
}
