//! The example and its coverage metadata are public fixtures.
use tessera::observe::{CapturePolicy, Classification, Grant::Metadata, coverage::Coverage};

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
    Ok(())
}
