//! Local Markdown preview. Evidence is data from a separate explicit check.
use super::{
    Project,
    doc_tests::{self, Example, Mode, Report, ResultKind, Site},
    interface::{Declaration, Evidence, InterfaceItem, prose_line},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub struct Options<'a> {
    pub expanded: bool,
    pub evidence: Option<&'a Report>,
    /// Link only to public declaration locators in this page's snapshot.
    pub source_links: bool,
}

pub const MAX_PAGE_BYTES: usize = 8 * 1024 * 1024;

impl Project {
    pub fn reference_page(&self, module: &Path, expanded: bool) -> Result<String, String> {
        self.render_reference(
            module,
            Options {
                expanded,
                ..Options::default()
            },
        )
    }

    pub fn render_reference(&self, module: &Path, options: Options<'_>) -> Result<String, String> {
        self.render_reference_inner(module, options, false)
    }

    fn render_reference_inner(
        &self,
        module: &Path,
        options: Options<'_>,
        require_current: bool,
    ) -> Result<String, String> {
        let mut out = String::from("# Public reference\n");
        let sites = self.doc_sites();
        let mut results = BTreeMap::new();
        let mut stale = false;
        if let Some(report) = options.evidence {
            results.extend(report.cases.iter().map(|case| (&case.fence, &case.result)));
            if self.current_doc_report(module, report)
                && results.len() == report.cases.len()
                && self.complete_doc_report(&sites, &results, report)
            {
                writeln!(out, "\nDocumentation example evidence: current report.").unwrap();
            } else {
                if require_current {
                    return Err(
                        "documentation evidence is stale or incomplete; rerun tessera test --doc"
                            .into(),
                    );
                }
                results.clear();
                stale = true;
                writeln!(out, "\nDocumentation example evidence: stale.").unwrap();
            }
        }
        let mut page = Page {
            project: self,
            root: module,
            options,
            sites,
            results,
            stale,
            linked_sources: BTreeSet::new(),
            out,
        };
        page.write_module(module, "")?;
        Ok(page.out)
    }

    fn complete_doc_report(
        &self,
        sites: &BTreeMap<PathBuf, (usize, PathBuf)>,
        results: &BTreeMap<&Site, &ResultKind>,
        report: &Report,
    ) -> bool {
        let examples = self.doc_examples();
        if examples.len() != results.len() {
            return false;
        }
        let (mut passed, mut failed, mut illustrations) = (0, 0, 0);
        for example in examples {
            let Some(&result) = results.get(&site(sites, &example)) else {
                return false;
            };
            match (example.mode, result) {
                (Mode::Illustration, ResultKind::Illustration) => illustrations += 1,
                (Mode::Run | Mode::Usage, ResultKind::Passed) => passed += 1,
                (Mode::Reject(class), ResultKind::ExpectedDiagnostic { diagnostic })
                    if class == *diagnostic =>
                {
                    passed += 1
                }
                (Mode::Reject(class), ResultKind::UnexpectedPass { expected })
                    if class == *expected =>
                {
                    failed += 1
                }
                (
                    Mode::Reject(class),
                    ResultKind::UnexpectedDiagnostic {
                        diagnostic,
                        expected: Some(expected),
                    },
                ) if class == *expected && class != *diagnostic => failed += 1,
                (Mode::Run | Mode::Usage, ResultKind::ExecutionFailed { .. })
                | (
                    Mode::Run | Mode::Usage | Mode::Invalid,
                    ResultKind::UnexpectedDiagnostic { expected: None, .. },
                ) => failed += 1,
                _ => return false,
            }
        }
        (passed, failed, illustrations) == (report.passed, report.failed, report.illustrations)
    }

    /// Gates a local publication after the caller explicitly runs doc tests.
    /// The CLI never calls this with a deserialized preview report.
    pub fn checked_reference(&self, report: &Report, source_links: bool) -> Result<String, String> {
        if report.failed != 0
            || report.cases.iter().any(|case| {
                !matches!(
                    case.result,
                    ResultKind::Passed
                        | ResultKind::ExpectedDiagnostic { .. }
                        | ResultKind::Illustration
                )
            })
        {
            return Err("documentation checks failed; reference was not published".into());
        }
        self.render_reference_inner(
            &self.workspace.entry,
            Options {
                expanded: false,
                evidence: Some(report),
                source_links,
            },
            true,
        )
    }
}

struct Page<'a> {
    project: &'a Project,
    root: &'a Path,
    options: Options<'a>,
    sites: BTreeMap<PathBuf, (usize, PathBuf)>,
    results: BTreeMap<&'a Site, &'a ResultKind>,
    stale: bool,
    linked_sources: BTreeSet<String>,
    out: String,
}

impl Page<'_> {
    fn write_module(&mut self, module: &Path, prefix: &str) -> Result<(), String> {
        let resolved = self
            .project
            .files
            .get(module)
            .ok_or("unknown interface module")?;
        for (name, binding) in &resolved.bindings {
            if !binding.public {
                continue;
            }
            let name = format!("{prefix}{name}");
            let item =
                self.project
                    .interface_item(self.root, &name, false, self.options.expanded)?;
            writeln!(self.out, "\n## `{name}`\n").unwrap();
            self.write_item(&item)?;
            if item.origin.definition.is_none() {
                self.write_module(&item.origin.module, &format!("{name}."))?;
            }
        }
        Ok(())
    }

    fn write_item(&mut self, item: &InterfaceItem<'_>) -> Result<(), String> {
        let mut examples = Vec::new();
        let edition = self.project.files[item.doc_module].module.edition;
        doc_tests::extract(item.doc_module, edition, item.docs, &mut examples);
        let mut fences = examples.iter().peekable();
        for doc in item.docs {
            let line = doc.line + 1;
            while fences.peek().is_some_and(|fence| fence.end_line < line) {
                fences.next();
            }
            if fences.peek().is_none_or(|fence| line < fence.line) {
                writeln!(self.out, "{}", plain_text(prose_line(doc))).unwrap();
            }
        }
        let details = item.details(
            &item.name,
            |path| self.sites[path].1.display().to_string(),
            false,
        );
        self.out.push('\n');
        code(&mut self.out, &details);
        if self.options.source_links
            && let Some(source) = &item.source
        {
            let (package, module) = &self.sites[source.module];
            let line = source.declaration.line + 1;
            let column = source.declaration.start + 1;
            let hash = blake3::hash(module.as_os_str().as_encoded_bytes());
            let id = format!(
                "source-{package}-{hash}-{}-{line}-{column}",
                source.snapshot
            );
            writeln!(self.out, "\n[Source snapshot](#{id})").unwrap();
            if self.linked_sources.insert(id.clone()) {
                writeln!(self.out, "\n<a id=\"{id}\"></a>\n").unwrap();
                code(
                    &mut self.out,
                    &format!(
                        "{}:{line}:{column} `{}`\nSnapshot: {}",
                        module.display(),
                        source.declaration.text,
                        source.snapshot,
                    ),
                );
            }
        }
        for example in &examples {
            self.write_example(item, example);
        }
        if self.out.len() > MAX_PAGE_BYTES {
            return Err("public reference exceeds 8 MiB; select a smaller module".into());
        }
        Ok(())
    }

    fn write_example(&mut self, item: &InterfaceItem<'_>, example: &Example) {
        let site = site(&self.sites, example);
        let result = if example.mode == Mode::Illustration {
            "illustration (unchecked)"
        } else if self.stale {
            "stale"
        } else {
            match self.results.get(&site) {
                Some(ResultKind::Passed) => "passed (reference CPU)",
                Some(ResultKind::ExpectedDiagnostic { .. }) => "rejected as expected",
                Some(_) => "failed",
                None => "unchecked",
            }
        };
        self.out.push('\n');
        code(
            &mut self.out,
            &format!(
                "Example {}:{}: {result}",
                site.module.display(),
                example.line
            ),
        );
        if example.mode == Mode::Illustration
            || (example.mode == Mode::Run
                && matches!(self.results.get(&site), Some(ResultKind::Passed)))
        {
            code(&mut self.out, &example.source);
        }
        // A row is an authored expectation, never output from an example run.
        if !matches!(
            item.declaration,
            Declaration::Definition {
                evidence: Evidence::Missing | Evidence::Conditional { .. },
                ..
            }
        ) && let Some(table) = example.usage()
        {
            code(
                &mut self.out,
                &format!("Usage (expected rows): {}", table.header.text),
            );
            for row in table.rows {
                code(
                    &mut self.out,
                    &format!("  {} ⇒ {}", row.arguments.text, row.expected.text),
                );
            }
        }
    }
}

fn site(sites: &BTreeMap<PathBuf, (usize, PathBuf)>, example: &Example) -> Site {
    let (package, module) = &sites[&example.file];
    Site {
        package: *package,
        module: module.clone(),
        line: example.line,
    }
}

fn code(out: &mut String, value: &str) {
    for line in value.lines() {
        writeln!(out, "    {}", line.replace(char::is_control, "�")).unwrap();
    }
}

fn plain_text(value: &str) -> String {
    let mut out = String::new();
    let mut chars = value.trim_start().chars().peekable();
    let mut previous = ' ';
    while let Some(ch) = chars.next() {
        // Character references do not participate in Markdown parsing.
        match ch {
            '&' | '<' | '>' | '`' | '*' | '_' | '~' | '[' | ']' | '(' | ')' | '!' | '#' | '|'
            | '\\' | '$' | '+' | '-' | ':' | '@' | '=' => {
                write!(out, "&#{};", u32::from(ch)).unwrap();
            }
            '.' if previous.is_ascii_digit()
                || chars.peek().is_some_and(|next| !next.is_whitespace()) =>
            {
                out.push_str("&#46;");
            }
            ch if ch.is_control() => out.push('�'),
            _ => out.push(ch),
        }
        previous = ch;
    }
    out
}
