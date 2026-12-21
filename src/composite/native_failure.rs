// Included in native executables, which link only std. Source spans are
// serialized at build time; only runtime messages and counts need encoding.
define_failure_class!();

#[derive(Clone, Copy, Debug)]
pub struct Site {
    pub operation: &'static str,
    pub declaration: &'static str,
    pub call: &'static str,
    pub related: &'static str,
}

impl Site {
    pub const fn new(operation: &'static str) -> Self {
        Self {
            operation,
            declaration: "",
            call: "",
            related: "",
        }
    }

    #[cold]
    #[inline(never)]
    pub fn fail(self, class: FailureClass, message: impl Into<String>) -> NativeFailure {
        NativeFailure {
            site: self,
            class,
            message: message.into(),
            display_line: None,
            counts: None,
        }
    }
}

#[derive(Debug)]
pub struct NativeFailure {
    site: Site,
    class: FailureClass,
    message: String,
    display_line: Option<usize>,
    counts: Option<(&'static str, usize, usize)>,
}

impl NativeFailure {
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

    #[allow(dead_code)] // Used by scalar kernels' plain-text diagnostics.
    fn with_display_line(mut self, line: usize) -> Self {
        self.display_line = Some(line);
        self
    }

    #[allow(dead_code)] // Used by embedded array kernels.
    fn at_call(mut self, call: &'static str) -> Self {
        self.site.call = call;
        self
    }

    pub fn json(&self) -> String {
        use std::fmt::Write;
        let class = self.class.as_str();
        let mut out = format!(
            "{{\"class\":\"{class}\",\"operation\":{},\"message\":{}",
            json_string(self.site.operation),
            json_string(&self.message),
        );
        for (key, span) in [
            ("declaration", self.site.declaration),
            ("call", self.site.call),
            ("related", self.site.related),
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
        out.push('}');
        out
    }
}

impl std::fmt::Display for NativeFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(line) = self.display_line {
            write!(f, "line {line}: ")?;
        }
        f.write_str(&self.message)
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
