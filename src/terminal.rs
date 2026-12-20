//! Only the CLI decorates output. Each stream decides independently.
use std::{
    env,
    fmt::Write,
    io::{self, IsTerminal},
};
use tessera::{
    Analysis, Graph, RunOutput, Safety, Suggestions,
    verification::{Report, lean},
};

const TITLE: &str = "1;36";
const BOLD: &str = "1";
const MUTED: &str = "2";
const TYPE: &str = "35";
const OK: &str = "32";
const WARN: &str = "33";
const BAD: &str = "1;31";

pub struct Terminal {
    pretty: bool,
    color: bool,
}

impl Terminal {
    fn detect(stream: impl IsTerminal) -> Self {
        let pretty = stream.is_terminal() && env::var_os("TERM").is_none_or(|v| v != "dumb");
        Self {
            pretty,
            color: pretty && env::var_os("NO_COLOR").is_none_or(|v| v.is_empty()),
        }
    }

    pub fn stdout() -> Self {
        Self::detect(io::stdout())
    }

    fn paint(&self, style: &str, s: &str) -> String {
        if self.color {
            format!("\x1b[{style}m{s}\x1b[0m")
        } else {
            s.to_owned()
        }
    }

    fn heading(&self, title: &str) -> String {
        self.paint(TITLE, &format!("\n  ── {title}"))
    }

    pub fn file(&self, path: &str) {
        if self.pretty {
            println!("\n  {}  {}", self.paint(TITLE, "◇"), self.paint(BOLD, path));
        } else {
            println!("{path}");
        }
    }

    pub fn analysis(&self, g: &Graph, a: &Analysis) {
        if !self.pretty {
            print!("{}{a}", g.signature());
            return;
        }
        println!(
            "     {}",
            self.paint(TYPE, g.signature().trim_end().trim_start_matches("Types: "))
        );
        if !a.contracts.is_empty() {
            println!("{}", self.heading("Entry contract"));
            for item in &a.contracts {
                let (label, body) = item.split_once(": ").unwrap_or(("", item));
                let (style, mark) = match label {
                    "assumed" => (TYPE, "⊢"),
                    "inferred on return" => (OK, "✓"),
                    "refuted" => (BAD, "✗"),
                    _ => (WARN, "?"),
                };
                println!(
                    "     {}  {body}",
                    self.paint(style, &format!("{mark} {label:<18}"))
                );
            }
        }
        if !a.guarantees.is_empty() {
            println!("{}", self.heading("On success"));
            let rows = a
                .guarantees
                .iter()
                .filter_map(|s| s.split_once(": "))
                .collect::<Vec<_>>();
            print!("{}", self.fields(&rows));
        }
        if a.safety == Safety::Impossible {
            println!("{}", self.heading("No input can succeed"));
        } else if !a.guards.is_empty() {
            println!("{}", self.heading("Runtime conditions"));
        } else {
            println!(
                "\n     {}  No unresolved length or arithmetic checks.",
                self.paint(OK, "✓")
            );
        }
        for guard in &a.guards {
            let mark = if a.safety == Safety::Impossible {
                self.paint(BAD, "✗")
            } else {
                self.paint(WARN, "│")
            };
            println!("     {mark}  {guard}");
        }
    }

    fn fields(&self, rows: &[(&str, &str)]) -> String {
        let width = rows
            .iter()
            .map(|(k, _)| k.chars().count())
            .max()
            .unwrap_or(0);
        let mut out = String::new();
        for (name, value) in rows {
            writeln!(
                out,
                "     {}  {}  {value}",
                self.paint(BOLD, &format!("{name:width$}")),
                self.paint(MUTED, "│")
            )
            .unwrap();
        }
        out
    }

    pub fn output(&self, result: &RunOutput, title: &str) -> String {
        if !self.pretty {
            return result.to_string();
        }
        let mut out = String::new();
        if !result.trace.is_empty() {
            writeln!(out, "{}", self.heading("Execution trace")).unwrap();
            let width = result
                .trace
                .iter()
                .map(|r| r.pipeline.chars().count())
                .max()
                .unwrap_or(0);
            for (i, row) in result.trace.iter().enumerate() {
                writeln!(
                    out,
                    "     {}  {:width$}  {}",
                    self.paint(TITLE, &format!("%{i:<3}")),
                    row.pipeline,
                    self.paint(TYPE, &row.ty)
                )
                .unwrap();
                write!(out, "       {}  ", self.paint(MUTED, "↳")).unwrap();
                // Trace values contain only numeric data. Wrap at element
                // boundaries, keeping ordered (key, count) pairs together.
                let mut col = 0;
                for word in row.value.split_inclusive(if row.value.starts_with("[(") {
                    "), "
                } else {
                    ", "
                }) {
                    if col > 0 && col + word.len() > 68 {
                        out.push_str("\n          ");
                        col = 0;
                    }
                    out.push_str(word);
                    col += word.len();
                }
                out.push('\n');
            }
        }
        writeln!(out, "{}", self.heading(title)).unwrap();
        let rows = result
            .fields
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect::<Vec<_>>();
        out.push_str(&self.fields(&rows));
        out
    }

    pub fn sample(&self, result: &RunOutput) {
        if self.pretty {
            print!("{}", self.output(result, "Sample passed"));
        } else {
            println!("Sample passed: {result}");
        }
    }

    pub fn repairs(&self, options: &[tessera::Repair]) {
        if options.is_empty() {
            self.note("No distinguishing repair found in the supported clause combinations.");
            return;
        }
        println!(
            "{}",
            self.heading("Alternative repairs · original unchanged")
        );
        for (i, r) in options.iter().enumerate() {
            let (keep, reject) = match r.keeps {
                tessera::Kept::A => ("A", "B"),
                tessera::Kept::B => ("B", "A"),
            };
            println!(
                "\n     {}  keeps {keep}, rejects {reject}",
                self.paint(BOLD, &format!("Option {}", i + 1))
            );
            for line in &r.additions {
                println!("       {}  {line}", self.paint(OK, "+"));
            }
            println!("       {}  {}", self.paint(OK, "Complete:"), r.reason);
            if let Some(witness) = &r.counterexample {
                println!(
                    "          {} {witness}",
                    self.paint(BAD, "Program counterexample:")
                );
                continue;
            }
            match r.inferred_on_return {
                Some(true) => println!(
                    "          {}",
                    self.paint(OK, "Program: all promises inferred on return.")
                ),
                Some(false) => println!(
                    "          {}",
                    self.paint(WARN, "Program: could not establish all promises.")
                ),
                None => {}
            }
        }
    }

    pub fn discovery(&self, count: usize, d: &tessera::Discovery) {
        self.note(&format!(
            "{count} programs · estimated description cost: {} → {} units",
            d.before, d.after
        ));
        if d.helpers.is_empty() {
            self.note("No helper reduced the estimated cost.");
        }
        for h in &d.helpers {
            let title = if self.pretty {
                self.heading(&h.name)
            } else {
                format!("\n{}:", h.name)
            };
            println!(
                "{title}  {} uses · {} units overhead · {}",
                h.uses,
                h.cost,
                self.paint(OK, &format!("{} saved", h.saved))
            );
            for line in h.source.lines() {
                println!(
                    "     {}",
                    self.paint(if line.contains('←') { BOLD } else { TYPE }, line)
                );
            }
            if !h.quotas.is_empty() {
                self.note(&format!(
                    "Observed k: {:?} · checked again at specialization",
                    h.quotas
                ));
            }
        }
    }

    pub fn contract_proofs(&self, r: &Report) {
        for receipt in &r.receipts {
            let scopes = r
                .contracts
                .iter()
                .filter(|c| c.claim == receipt.claim)
                .map(|c| match c.quota {
                    None => c.name.clone(),
                    Some(k) => format!("{} (k={k})", c.name),
                })
                .collect::<Vec<_>>();
            if scopes.is_empty() {
                continue;
            }
            let action = if receipt.issued_on == r.revision && receipt.cached_id.is_some() {
                "reused from disk:"
            } else if receipt.issued_on == r.revision {
                "checked"
            } else {
                "reused"
            };
            let scope = if receipt.claim == tessera::verification::Claim::SharedFrequency {
                "all ranking requests"
            } else if receipt.claim.is_projection() {
                "all k ≤ cap"
            } else {
                "all k"
            };
            self.success(&format!(
                "{} {action} {} for {scope} (list model): {}.",
                receipt.evidence.checker,
                receipt.evidence.rule,
                scopes.join(", ")
            ));
        }
    }

    pub fn synthesis(&self, s: &tessera::Synthesis, report: Option<&Report>) {
        if s.graph.is_report() {
            self.success(s.reason);
        } else {
            self.success(&format!("Complete: {}", s.reason));
        }
        let stats = &s.search;
        if stats.shared > 0 {
            self.note(&format!(
                "Shared graph: {} → {} operations.",
                stats.stages + stats.shared,
                stats.stages
            ));
        }
        if stats.rank_alternatives > 0 {
            self.note(&format!(
                "Joint search: {} plans scored. Full rankings: {} → {}. Bounded entries: {} → {}.",
                stats.rank_alternatives + 1,
                stats.before.full,
                stats.after.full,
                stats.before.bounded_entries,
                stats.after.bounded_entries
            ));
        }
        if s.graph.is_quantile() {
            self.note("Solved the two count bounds for the admissible rank.");
        } else if s.graph.is_report() {
            self.note("Generated from scalar formulas.");
        } else if stats.transitions > 0 {
            self.note(&format!(
                "Guided search: {} backward steps, {} depths skipped, {} extensions pruned.",
                stats.transitions, stats.depths_skipped, stats.pruned
            ));
        } else {
            self.note("Search: forward enumeration.");
        }
        if !s.helpers.is_empty() {
            self.success(&format!("Checked helpers: {}", s.helpers.join(", ")));
        }
        if self.pretty {
            println!(
                "{}  {}",
                self.heading("Generated program"),
                self.paint(MUTED, &format!("{} candidates checked", s.candidates))
            );
            for line in s.source.lines() {
                let style = if line.starts_with("f(") { BOLD } else { TYPE };
                println!("     {}", self.paint(style, line));
            }
        } else {
            println!(
                "Generated program ({} candidates checked):\n{}",
                s.candidates, s.source
            );
        }
        if s.graph.is_report() {
            self.success("All formulas inferred. Arithmetic is checked at runtime.");
        } else {
            self.success("All promises inferred. No unresolved length or arithmetic checks.");
        }
        println!("{}", self.plan(&s.graph));
        match report {
            None => self.note("Lean: skipped (--no-lean)."),
            Some(r) if r.receipts.is_empty() => self.note("Lean: no eligible prefix obligations."),
            Some(r) => {
                self.contract_proofs(r);
                for receipt in &r.receipts {
                    if receipt.claim.is_contract() {
                        continue;
                    }
                    let detail = if r.sites.len() > 1 {
                        format!(" · {}", receipt.claim)
                    } else {
                        String::new()
                    };
                    self.success(&format!(
                        "{} {} {} (prefix list model){detail}.",
                        receipt.evidence.checker,
                        if receipt.cached_id.is_some() {
                            "reused from disk:"
                        } else {
                            "checked"
                        },
                        receipt.evidence.rule
                    ));
                }
            }
        }
    }

    pub fn suggestions(&self, path: &str, s: &Suggestions) -> String {
        let mut out = if self.pretty {
            format!("\n  {}  {}", self.paint(TITLE, "◇"), self.paint(BOLD, path))
        } else {
            path.to_owned()
        };
        for (title, lines, glyph, style) in [
            ("Already declared", &s.declared, "│", MUTED),
            ("New promises on return", &s.promises, "+", OK),
            ("Input requirements for review", &s.requirements, "⊢", TYPE),
            (
                "Runtime conditions after proposed requirements",
                &s.remaining,
                "│",
                WARN,
            ),
        ] {
            if self.pretty {
                out.push('\n');
                out.push_str(&self.heading(title));
            } else {
                write!(out, "\n{title}:").unwrap();
            }
            if lines.is_empty() {
                if self.pretty {
                    out.push_str(&self.paint(MUTED, "  ·  none"));
                } else {
                    out.push_str(" none");
                }
            }
            for line in lines {
                if self.pretty {
                    write!(out, "\n     {}  {line}", self.paint(style, glyph)).unwrap();
                } else {
                    write!(out, "\n  {line}").unwrap();
                }
            }
        }
        out
    }

    pub fn specification(&self, verdict: &tessera::Specification) {
        use tessera::Specification::*;
        match verdict{
            Report=>self.success("Report: each admitted input determines ordered values or arithmetic failure."),
            Complete(reason)=>self.success(&format!("Complete: exactly one output per admitted input.\n{reason}")),
            Ambiguous{input,first,second}=>{
                println!("{}",self.message(WARN,"≠","Ambiguous: both outputs satisfy every promise."));
                print!("{}",self.fields(&[("input",&format!("{input:?}")),("output A",&format!("{first:?}")),("output B",&format!("{second:?}"))]));
            }
            NoOutput{input,reason}=>self.failure(&format!("No valid output for input {input:?}.\n{reason}")),
            Inconclusive{tested}=>println!("{}",self.message(WARN,"?",&format!("Inconclusive: {tested} admitted test cases. Bounded search cannot establish completeness."))),
        }
    }

    pub fn plan(&self, g: &Graph) -> String {
        if !self.pretty {
            return g.plan(false);
        }
        let mut out = self.heading("Execution plan");
        let (sites, skipped) = g.prefix_decisions();
        if let Some(slot) = skipped {
            write!(
                out,
                "\n     Prefix search budget exhausted; reference prefixes from %{slot}."
            )
            .unwrap();
        }
        if sites.is_empty() {
            out.push_str("\n     Reference plan · no eligible prefix rewrite.");
        } else {
            let rows = sites
                .iter()
                .map(|s| {
                    (
                        format!("%{} → %{}", s.producer, s.take),
                        s.claim.to_string(),
                        lean::theorem(s.claim),
                    )
                })
                .collect::<Vec<_>>();
            let width = rows
                .iter()
                .map(|(_, claim, _)| claim.len())
                .max()
                .unwrap_or(0);
            for (site, claim, rule) in rows {
                write!(
                    out,
                    "\n     {}  {claim:width$}  {}",
                    self.paint(TYPE, &format!("{site:<10}")),
                    self.paint(MUTED, rule)
                )
                .unwrap();
            }
            out.push_str("\n     Single use · strict take · Lean list model\n     Rust execution and graph matching tested separately.");
        }
        out
    }

    pub fn reuse(&self, r: &Report) {
        if !self.pretty {
            print!("{r}");
            return;
        }
        if let Some(id) = r.source_id {
            self.note(&format!("Resolved source: {id}"));
        }
        if let Some(edition) = r.source_edition {
            self.note(&format!("Source edition: {edition}"));
        }
        println!(
            "{}  {}",
            self.heading(&format!("Revision {}", r.revision)),
            self.paint(
                MUTED,
                &format!("{:.3} ms", r.elapsed.as_secs_f64() * 1000.0)
            )
        );
        println!(
            "     {} operations · {} new or affected · {} prefix sites",
            r.operations,
            r.changed,
            r.sites.len()
        );
        println!(
            "     {} retained · {} restored · {} checked · {} from disk · {} inactive",
            r.retained,
            r.restored,
            r.checked,
            r.cached,
            r.inactive.len()
        );
        for receipt in &r.receipts {
            let e = &receipt.evidence;
            println!(
                "     {}  {} · {} on revision {}",
                self.paint(OK, "✓"),
                receipt.claim,
                receipt
                    .cached_id
                    .as_ref()
                    .map_or_else(|| "checked".into(), |id| format!("loaded {id} from disk")),
                receipt.issued_on
            );
            println!("        {} · {}", e.checker, e.rule);
            println!(
                "        {}",
                self.paint(MUTED, &format!("axioms: {}", e.axioms.join(", ")))
            );
        }
        for c in &r.inactive {
            println!("     {}  {c} · no longer required", self.paint(MUTED, "−"));
        }
    }

    fn message(&self, style: &str, glyph: &str, text: &str) -> String {
        if !self.pretty {
            return text.to_owned();
        }
        format!(
            "\n     {}  {}",
            self.paint(style, glyph),
            text.replace('\n', "\n        ")
        )
    }

    pub fn success(&self, text: &str) {
        println!("{}", self.message(OK, "✓", text));
    }
    pub fn note(&self, text: &str) {
        println!("{}", self.message(MUTED, "·", text));
    }
    pub fn failure(&self, text: &str) {
        println!("{}", self.message(BAD, "✗", text));
    }

    pub fn status(&self, failed: bool) {
        let label = if failed {
            "failed"
        } else {
            "requested checks passed"
        };
        if self.pretty {
            let (style, mark) = if failed { (BAD, "✗") } else { (OK, "✓") };
            println!(
                "\n  {}  {}\n",
                self.paint(style, mark),
                self.paint(style, &format!("Status: {label}"))
            );
        } else {
            println!("Status: {label}");
        }
    }
}

pub fn error(text: &str) {
    use io::Write as _;
    let message = Terminal::detect(io::stderr()).message(BAD, "✗", text);
    let _ = writeln!(io::stderr().lock(), "{message}");
}
