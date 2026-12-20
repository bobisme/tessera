use tessera::modules::{Project, TestDeclarationId, TestRowId};

pub fn list(args: &[String]) -> Result<String, String> {
    const USAGE: &str = "usage: tessera test --list [PATH] [--json]";
    let (mut list, mut json, mut path) = (false, false, None);
    for arg in args {
        match arg.as_str() {
            "--list" if !list => list = true,
            "--json" if !json => json = true,
            value if !value.starts_with('-') && path.is_none() => path = Some(value),
            _ => return Err(USAGE.into()),
        }
    }
    if !list {
        return Err(USAGE.into());
    }
    let suite = Project::discover_tests(path.unwrap_or("."))?;
    if json {
        return serde_json::to_string_pretty(
            &suite.cases.iter().map(|case| &case.id).collect::<Vec<_>>(),
        )
        .map_err(|e| e.to_string());
    }
    Ok(suite
        .cases
        .iter()
        .map(|case| {
            let id = &case.id;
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
        })
        .collect::<Vec<_>>()
        .join("\n"))
}
