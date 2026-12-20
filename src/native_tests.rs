use std::process::ExitCode;
use tessera::{
    modules::{Project, TestCaseId, TestDeclarationId, TestRowId},
    testing::Status,
};

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    const USAGE: &str = "usage: tessera test [--list] [PATH] [--json]";
    let (mut list, mut json, mut path) = (false, false, None);
    for arg in args {
        match arg.as_str() {
            "--list" if !list => list = true,
            "--json" if !json => json = true,
            "--integration" => {
                return Err("this runtime has no granted integration test providers".into());
            }
            value if !value.starts_with('-') && path.is_none() => path = Some(value),
            _ => return Err(USAGE.into()),
        }
    }
    let suite = Project::discover_tests(path.unwrap_or("."))?;
    if list {
        if json {
            let ids: Vec<_> = suite.cases.iter().map(|case| &case.id).collect();
            println!(
                "{}",
                serde_json::to_string_pretty(&ids).map_err(|e| e.to_string())?
            );
        } else {
            for case in &suite.cases {
                println!("{}", identity(&case.id));
            }
        }
        return Ok(ExitCode::SUCCESS);
    }
    let report = suite.run();
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
        );
    } else {
        for case in &report.cases {
            let status = match case.status {
                Status::Passed => "PASS",
                Status::Failed => "FAIL",
                Status::Unsupported => "UNSUPPORTED",
            };
            println!("{status} {}", identity(&case.id));
            if let Some(detail) = &case.detail {
                println!("  {detail}");
            }
            if let Some(failure) = &case.failure {
                println!("  {failure}");
            }
        }
        println!(
            "unit: {} passed; {} failed; {} unsupported",
            report.passed, report.failed, report.unsupported
        );
    }
    Ok(if report.failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn identity(id: &TestCaseId) -> String {
    let declaration = match &id.declaration {
        TestDeclarationId::Test(name) => format!("test {name:?}"),
        TestDeclarationId::Table(name) => format!("test {name}"),
        TestDeclarationId::Property(name) => format!("property {name:?}"),
    };
    let row = match &id.row {
        Some(TestRowId::Label(name)) => format!(" [{name:?}]"),
        Some(TestRowId::Ordinal(n)) => format!(" [{n}]"),
        None => String::new(),
    };
    format!("{}::{declaration}{row}", id.module)
}
