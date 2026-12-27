// This shared diagnostic renderer needs only std. Source spans are serialized
// at build time; only runtime messages and counts need encoding.
define_failure_class!();

/// Why a build stops where `tessera run` goes on. `beyond.rs` has the same text
/// for native builds.
pub(crate) const INT_LIMIT: &str =
    "this Int needs more than 64 bits, the limit of native builds; tessera run has no such limit";

#[derive(Clone, Copy, Debug)]
pub struct Site {
    pub operation: &'static str,
    pub declaration: &'static str,
    pub call: &'static str,
    pub related: &'static [&'static str],
}

impl Site {
    pub const fn new(operation: &'static str) -> Self {
        Self {
            operation,
            declaration: "",
            call: "",
            related: &[],
        }
    }

    #[cold]
    #[inline(never)]
    pub fn fail(self, class: FailureClass, message: impl Into<String>) -> NativeFailure {
        let message = message.into();
        // An Int can reach the limit of a build in any operation.
        let class = if message.starts_with(INT_LIMIT) { FailureClass::ResourceLimit } else { class };
        NativeFailure {
            site: self,
            class,
            message,
            json_message: None,
            display_line: None,
            counts: None,
            cleanup: Vec::new(),
            related: Vec::new(),
            target: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct NativeFailure {
    site: Site,
    pub(crate) class: FailureClass,
    message: String,
    json_message: Option<Box<str>>,
    display_line: Option<usize>,
    counts: Option<(&'static str, usize, usize)>,
    cleanup: Vec<NativeFailure>,
    related: Vec<&'static str>,
    target: Option<&'static str>,
}

impl From<&str> for NativeFailure {
    fn from(message: &str) -> Self {
        Site::new("").fail(FailureClass::Diagnostic, message)
    }
}

impl NativeFailure {
    pub fn new(class: FailureClass, operation: &'static str, message: impl Into<String>) -> Self {
        Site::new(operation).fail(class, message)
    }

    fn at_site(mut self, site: Site) -> Self {
        self.site = site;
        self
    }

    fn annotate_task(&mut self, path: &impl std::fmt::Display) {
        use std::fmt::Write;
        write!(self.message, " [task {path}]").unwrap();
    }

    fn secondary_task(&mut self, path: &impl std::fmt::Display, failure: Self) {
        use std::fmt::Write;
        write!(
            self.message,
            "\nsecondary task failure at {path} ({}): {}",
            failure.class.as_str(),
            failure.message
        )
        .unwrap();
        self.related.extend(
            [failure.site.declaration, failure.site.call]
                .into_iter()
                .filter(|span| !span.is_empty()),
        );
        self.related.extend(failure.related.iter().copied());
        self.push_cleanup(failure);
    }
    fn with_target(mut self, target: &'static str) -> Self {
        self.target = Some(target);
        self
    }

    fn with_related_io(mut self, origin: &Self) -> Self {
        self.related.extend(
            [origin.site.declaration, origin.site.call]
                .into_iter()
                .filter(|span| !span.is_empty()),
        );
        self.cleanup.clone_from(&origin.cleanup);
        self
    }

    fn push_cleanup(&mut self, failure: Self) {
        self.cleanup.push(failure);
    }

    pub fn class(&self) -> FailureClass {
        self.class
    }

    pub fn with_counts(mut self, unit: &'static str, observed: usize, permitted: usize) -> Self {
        self.counts = Some((unit, observed, permitted));
        self
    }

    pub fn with_message_prefix(mut self, prefix: &str) -> Self {
        self.message.insert_str(0, prefix);
        self
    }

    #[cold]
    fn with_json_message(mut self, message: impl Into<Box<str>>) -> Self {
        self.json_message = Some(message.into());
        self
    }

    #[cold]
    fn with_json_message_affixes(self, prefix: &str, suffix: &str) -> Self {
        let message = format!("{prefix}{}{suffix}", self.message);
        self.with_json_message(message)
    }

    #[allow(dead_code)] // Used by scalar kernels' plain-text diagnostics.
    fn with_display_line(mut self, line: usize) -> Self {
        self.display_line = Some(line);
        self
    }

    #[allow(dead_code)] // Used by embedded array kernels.
    fn at_array_call(mut self, caller: Site) -> Self {
        self.related.extend(
            [self.site.call, caller.call]
                .into_iter()
                .filter(|span| !span.is_empty()),
        );
        self.site.call = caller.declaration;
        self
    }

    #[allow(dead_code)] // Used by scalar contract predicates.
    fn in_predicate(mut self, clause: Site) -> Self {
        if !matches!(self.class, FailureClass::HostAbort | FailureClass::ResourceLimit) {
            self.class = FailureClass::PredicateEvaluation;
            if !clause.declaration.is_empty() {
                self.related.push(clause.declaration);
            }
        }
        self
    }

    pub fn json(&self) -> String {
        use std::fmt::Write;
        let class = self.class.as_str();
        let mut out = format!("{{\"class\":\"{class}\"");
        if !self.site.operation.is_empty() {
            write!(out, ",\"operation\":{}", json_string(self.site.operation)).unwrap();
        }
        write!(
            out,
            ",\"message\":{}",
            json_string(self.json_message.as_deref().unwrap_or(&self.message)),
        )
        .unwrap();
        for (key, span) in [
            ("declaration", self.site.declaration),
            ("call", self.site.call),
        ] {
            if !span.is_empty() {
                write!(out, ",\"{key}\":{span}").unwrap();
            }
        }
        if let Some((unit, observed, permitted)) = self.counts {
            write!(
                out,
                ",\"counts\":{{\"unit\":{},\"observed\":{observed},\"permitted\":{permitted}}}",
                json_string(unit),
            )
            .unwrap();
        }
        if !self.site.related.is_empty() || !self.related.is_empty() {
            out.push_str(",\"related\":[");
            for (index, span) in self.site.related.iter().chain(&self.related).enumerate() {
                if index != 0 {
                    out.push(',');
                }
                out.push_str(span);
            }
            out.push(']');
        }
        if let Some(target) = self.target {
            write!(out, ",\"target\":{}", json_string(target)).unwrap();
        }
        if !self.cleanup.is_empty() {
            out.push_str(",\"cleanup\":[");
            for (index, failure) in self.cleanup.iter().enumerate() {
                if index != 0 {
                    out.push(',');
                }
                out.push_str(&failure.json());
            }
            out.push(']');
        }
        out.push('}');
        out
    }
}

impl std::fmt::Display for NativeFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(line) = self.display_line {
            write!(f, "line {line}: ")?;
        }
        f.write_str(&self.message)?;
        for failure in &self.cleanup {
            write!(f, "\n  cleanup ({}): {failure}", failure.site.operation)?;
        }
        Ok(())
    }
}

fn json_string(text: &str) -> String {
    use std::fmt::Write;
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\0'..='\u{1f}' => write!(out, "\\u{:04x}", c as u32).unwrap(),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

fn native_main(
    run: impl FnOnce(&[String]) -> Result<String, NativeFailure>,
) -> std::process::ExitCode {
    let mut args: Vec<_> = std::env::args().skip(1).collect();
    let json = args
        .iter()
        .position(|arg| arg == "--json")
        .map(|i| args.remove(i))
        .is_some();
    match run(&args) {
        Ok(output) => {
            println!("{output}");
            std::process::ExitCode::SUCCESS
        }
        Err(error) => {
            if json {
                eprintln!("{}", error.json());
            } else {
                eprintln!("{error}");
            }
            std::process::ExitCode::FAILURE
        }
    }
}

fn native_stdin() -> Result<String, NativeFailure> {
    std::io::read_to_string(std::io::stdin())
        .map_err(|e| Site::new("input").fail(FailureClass::HostOperation, e.to_string()))
}
