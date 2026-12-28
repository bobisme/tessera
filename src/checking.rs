//! Checking every definition of a project, and finding all errors that do not
//! follow from each other (bn-2qphe).
//!
//! The first error that stops a check is the one that is reported first. Then
//! the other definitions are checked without any output, and each can add one
//! error of its own. A definition that uses a broken one adds none.
use crate::{CheckedProgram, warn_confusables};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};
use tessera::{
    modules::{
        CallSites, CertainFailure, Checked, Definition, HelperOutcome, Project, Resolved, Target,
        errors, unchecked_helper,
    },
    simulation::native,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Stops a check that wants one answer.
    Stop,
    Error,
    /// Something that is not written yet.
    Hole,
}

struct Found {
    target: Target,
    /// One-based line of the definition.
    line: usize,
    kind: Kind,
    message: String,
}

impl Found {
    /// The message without the name of the definition in front.
    fn unlabelled(&self) -> &str {
        let name = self.target.definition.as_deref().unwrap_or_default();
        let label = format!("{}:{name}: ", self.target.module.display());
        self.message.strip_prefix(&label).unwrap_or(&self.message)
    }
}

struct Checking<'a> {
    project: &'a Project,
    require_entry: bool,
    check: &'a mut CheckedProgram<'a>,
    note: &'a mut dyn FnMut(&str),
    /// Only collect errors from here on.
    quiet: bool,
    call_sites: CallSites,
    /// Helpers with a signature whose bodies are checked where they are called.
    by_calls: Vec<Target>,
    checked_entry: bool,
    found: Vec<Found>,
}

pub fn check_project<'a>(
    project: &'a Project,
    require_entry: bool,
    check: &'a mut CheckedProgram<'a>,
    mut note: impl FnMut(&str) + 'a,
) -> Result<(), Refused> {
    let mut checking = Checking {
        project,
        require_entry,
        check,
        note: &mut note,
        quiet: false,
        call_sites: CallSites::default(),
        by_calls: vec![],
        checked_entry: false,
        found: vec![],
    };
    match project.check_own_permissions() {
        Ok(unused) => {
            for unused in unused {
                checking.note(&unused);
            }
        }
        Err(refused) => {
            return Err(Refused {
                first: Some(refused),
                ..Refused::default()
            });
        }
    }
    checking.definitions(&|_| true);
    checking.contracts();
    checking.helpers();
    let broken = checking.found.iter().map(|f| f.target.clone()).collect();
    let stop = checking.found.iter().find(|found| found.kind == Kind::Stop);
    if let Some(first) = stop {
        let first = first.message.clone();
        let others = checking.independent(&first);
        let others = others.map(|found| found.message.clone()).collect();
        return Err(Refused {
            first: Some(first),
            others,
            broken,
        });
    }
    if !checking.found.is_empty() {
        return Err(Refused {
            first: None,
            others: checking.found.into_iter().map(|f| f.message).collect(),
            broken,
        });
    }
    if require_entry && !checking.checked_entry {
        return Err(Refused {
            first: None,
            others: vec![format!(
                "{}: no checkable entry for requested operation",
                project.workspace.entry.display()
            )],
            broken,
        });
    }
    Ok(())
}

/// The errors of the definitions of a project.
#[derive(Default)]
pub struct Refused {
    /// The one that stopped the check.
    first: Option<String>,
    others: Vec<String>,
    /// The definitions that have an error.
    broken: BTreeSet<Target>,
}

impl From<Refused> for String {
    fn from(refused: Refused) -> Self {
        refused.report(None)
    }
}

impl Refused {
    fn report(self, closing: Option<String>) -> String {
        match self.first {
            Some(first) => errors::report(first, self.others, closing),
            None => self.others.join("\n"),
        }
    }
}

/// Add the errors in the bodies of tests, properties and benches (bn-v0cq) to
/// those of the definitions.
/// `package` includes the package's `tests` folder.
pub fn with_tests(
    project: Project,
    package: bool,
    checked: Result<(), Refused>,
) -> Result<(), String> {
    let mut refused = checked.err().unwrap_or_default();
    let (suite, names) = project.with_tests(package);
    let mut found = names.found;
    found.extend(suite.body_errors(&refused.broken));
    for (file, source) in &names.simulations {
        // A program with errors is not compiled again.
        let program = refused.broken.is_empty().then(|| &suite.project);
        found.extend(native::check(file, source, program));
    }
    if refused.first.is_none() && refused.others.is_empty() {
        if found.is_empty() {
            return Ok(());
        }
        refused.first = Some(found.remove(0));
    }
    refused.others.extend(found);
    Err(refused.report(names.formatter))
}

/// Add to the error that stopped a run those of the other definitions that
/// `entry` uses. An error that checking does not find, such as one while the
/// program runs, stays alone.
pub fn all_of_run(project: &Project, entry: &Definition, first: String) -> String {
    let start = target(&project.workspace.entry, entry);
    let used = project.reachable(&start);
    all(project, first, &|target| used.contains(target), true)
}

/// Add to the error that stopped the checking of a file in an editor those of
/// its other definitions.
pub fn all_of_file(project: &Project, file: &Path, first: String) -> String {
    all(project, first, &|target| target.module == file, false)
}

fn all(project: &Project, first: String, within: &dyn Fn(&Target) -> bool, run: bool) -> String {
    let mut checking = Checking {
        project,
        require_entry: false,
        check: &mut |_, _, _, _, _, _| {},
        note: &mut |_| {},
        quiet: true,
        call_sites: CallSites::default(),
        by_calls: vec![],
        checked_entry: false,
        found: vec![],
    };
    checking.definitions(within);
    if run {
        checking.found.retain(|found| found.kind == Kind::Stop);
    } else {
        checking.contracts();
        checking.helpers();
        let wanted = |found: &Found| found.kind != Kind::Hole && within(&found.target);
        checking.found.retain(wanted);
    }
    let same = |found: &Found| match errors::place(&first) {
        Some((file, line, _)) => errors::place(found.unlabelled())
            .is_some_and(|(other, at, _)| (other, at) == (file, line)),
        None => found.unlabelled() == first,
    };
    if !checking.found.iter().any(same) {
        return first;
    }
    let others = checking.independent(&first);
    let others = others.map(|found| found.unlabelled().to_owned()).collect();
    errors::report(first, others, None)
}

fn target(file: &Path, def: &Definition) -> Target {
    Target {
        module: file.to_owned(),
        definition: Some(def.name.text.clone()),
    }
}

impl Checking<'_> {
    fn note(&mut self, text: &str) {
        if !self.quiet {
            (self.note)(text);
        }
    }

    fn found(&mut self, source: &Path, def: &Definition, kind: Kind, message: String) {
        self.found.push(Found {
            target: target(source, def),
            line: def.name.line + 1,
            kind,
            message,
        });
    }

    fn definitions(&mut self, within: &dyn Fn(&Target) -> bool) {
        let project = self.project;
        for (source, resolved) in project.check_order() {
            if !self.quiet {
                warn_confusables(source, &resolved.confusables);
            }
            let defs = &resolved.module.definitions;
            let entry = defs.iter().find(|d| d.name.text == "main").or_else(|| {
                if project.workspace.packages[&project.workspace.root]
                    .version
                    .is_none()
                {
                    defs.iter().rfind(|d| !d.is_type_declaration())
                } else {
                    None
                }
            });
            for def in defs.iter().filter(|def| within(&target(source, def))) {
                if let Err(message) = self.definition(source, resolved, def, entry) {
                    self.found(source, def, Kind::Stop, message);
                    self.quiet = true;
                }
            }
        }
    }

    fn definition(
        &mut self,
        source: &PathBuf,
        resolved: &Resolved,
        def: &Definition,
        entry: Option<&Definition>,
    ) -> Result<(), String> {
        let project = self.project;
        let require_entry = self.require_entry;
        let label = format!("{}:{}", source.display(), def.name.text);
        let selected =
            source == &project.workspace.entry && entry.is_some_and(|d| d.name == def.name);
        if def.is_type_declaration() {
            project.expanded_alias(source, def)?;
            return Ok(());
        }
        if !selected && !def.is_hole() && project.check_symbolic_helper(source, def)? {
            self.by_calls.push(target(source, def));
            self.note(&format!(
                "{label}: symbolic signature checked; body checked at call sites"
            ));
            return Ok(());
        }
        if !def.is_hole() && !project.provider_helper(source, def)? {
            match project.check_function_helper(source, def, &mut self.call_sites) {
                Ok(None) => {}
                Ok(Some(checked)) => {
                    self.note(&format!("{label}: {checked}"));
                    return Ok(());
                }
                Err(error) => {
                    self.found(source, def, Kind::Error, format!("{label}: {error}"));
                    return Ok(());
                }
            }
        }
        if !selected && !def.is_hole() && project.is_row_template(source, def) {
            self.by_calls.push(target(source, def));
            self.note(&format!("{label}: record rows checked at call sites"));
            return Ok(());
        }
        // A file without `main` falls back to its last definition, which
        // may be a library helper rather than a runnable entry.
        if (!selected || def.name.text != "main") && project.provider_helper(source, def)? {
            self.by_calls.push(target(source, def));
            self.note(&format!(
                "{label}: provider-backed helper checked at call sites"
            ));
            return Ok(());
        }
        if !selected
            && project
                .with_expanded_signature(source, def)?
                .product_input()?
            && !def.is_hole()
        {
            self.by_calls.push(target(source, def));
            self.note(&format!(
                "{label}: structural parameter types checked at call sites"
            ));
            return Ok(());
        }
        if def.is_hole() {
            if def.spec.is_some() {
                match def
                    .header()
                    .and_then(|header| tessera::specification(&header))
                {
                    Ok(verdict) => {
                        self.note(&format!(
                            "{label}: specification {verdict:?}; implementation missing"
                        ));
                    }
                    Err(e) => {
                        let message = format!("{label}: unchecked specification: {e}");
                        self.found(source, def, Kind::Hole, message);
                    }
                }
            }
            self.found(source, def, Kind::Hole, format!("{label}: unresolved hole"));
            return Ok(());
        }
        let target = tessera::modules::Target {
            module: source.clone(),
            definition: Some(def.name.text.clone()),
        };
        let holes: Vec<_> = project
            .reachable(&target)
            .iter()
            .filter_map(|t| {
                let d = project.definition(t)?;
                (d.is_hole() && !project.has_host_provider(t))
                    .then(|| format!("{}:{}", t.module.display(), d.name.text))
            })
            .collect();
        if !holes.is_empty() {
            let holes = holes.join(", ");
            let message = format!("{label}: conditional on {holes}; body unchecked");
            self.found(source, def, Kind::Hole, message);
            return Ok(());
        }
        // A selected definition other than `main` is only the last one in
        // the file, which may be a helper too.
        if (!selected || !require_entry && def.arguments().is_some_and(|count| count != 1))
            && self.call_sites.defer(project, source, def)
        {
            return Ok(());
        }
        let linked = project.link_definition(source, def)?;
        if let Some(plan) = linked.ordered_plan()? {
            for lint in plan.lints().into_iter().filter(|_| !self.quiet) {
                eprintln!("{}", linked.diagnostic(lint.replacen(":", ": warning:", 1)));
            }
            for note in plan.notes().into_iter().filter(|_| !self.quiet) {
                eprintln!("{}", linked.diagnostic(note.replacen(":", ": note:", 1)));
            }
            let program = selected && def.name.text == "main";
            let certain = plan.certain((!program).then_some(&def.name.text));
            self.certain(source, def, certain);
            if selected && require_entry {
                return Err(format!(
                    "{label}: sample or comparison checking requires an explicit host provider"
                ));
            }
            self.note(&format!(
                "{label}: type checked; no proof for provider-backed graph"
            ));
            self.call_sites.checked(&linked, Checked::Ordered(&plan));
            return Ok(());
        }
        if linked.requires_linked_scalars()
            || !tessera::report_header(&linked.source)
                && tessera::composite::Program::uses_extensions(&linked.source)
        {
            let program = linked
                .composite_program_with_failure()
                .map_err(|e| format!("{label}: {}", linked.execution_failure(e)))?;
            for lint in program.scalar_lints().into_iter().filter(|_| !self.quiet) {
                eprintln!("{}", linked.diagnostic(lint.replacen(":", ": warning:", 1)));
            }
            for note in program.scalar_notes().into_iter().filter(|_| !self.quiet) {
                eprintln!("{}", linked.diagnostic(note.replacen(":", ": note:", 1)));
            }
            let main = selected && def.name.text == "main";
            let certain = program.certain(&linked, (!main).then_some(&def.name.text));
            self.certain(source, def, certain);
            if selected && require_entry {
                return Err(format!(
                    "{label}: sample or comparison checking is unsupported for composite graphs"
                ));
            }
            self.note(&format!(
                "{label}: type checked; no proof for composite graph"
            ));
            self.call_sites
                .checked(&linked, Checked::Composite(&program));
            return Ok(());
        }
        let graph = linked
            .graph()
            .map_err(|e| format!("{label}: {}", linked.diagnostic(e)))?;
        self.call_sites.checked(&linked, Checked::Vector(&graph));
        if self.quiet {
            return Ok(());
        }
        // Only the checked package's own definitions; dependencies are
        // their authors' to declare.
        let own = &project.workspace.packages[&project.workspace.root];
        if def.public
            && source.starts_with(&own.source)
            && let Ok(text) = std::fs::read_to_string(source)
        {
            let found =
                tessera::lint::checked_hidden_preconditions(project, source, &text, def, &graph);
            for hidden in found {
                eprintln!(
                    "{}:{}:{}: {}: {}",
                    source.display(),
                    def.name.line + 1,
                    def.name.start + 1,
                    if hidden.declarable { "warning" } else { "note" },
                    tessera::lint::message(&def.name.text, &hidden)
                );
            }
        }
        self.checked_entry |= selected;
        (self.check)(
            &label,
            graph,
            selected,
            project.verification_id(&target)?,
            resolved.module.edition,
            &|report| linked.original_lines(source, report),
        );
        Ok(())
    }

    /// Refuse a program that cannot end well. A failure that some run can avoid is
    /// only a note.
    fn certain(&mut self, source: &Path, def: &Definition, found: Vec<CertainFailure>) {
        let mut refused = false;
        for CertainFailure { fatal, message } in found {
            if !fatal {
                if !self.quiet {
                    eprintln!("{}", message.replacen(": ", ": note: ", 1));
                }
            } else if !std::mem::replace(&mut refused, true) {
                self.found(source, def, Kind::Error, message);
            }
        }
    }

    fn contracts(&mut self) {
        let project = self.project;
        for (source, resolved) in project.check_order() {
            for found in project.check_scalar_contracts(source) {
                let (file, name, message) = (source.display(), &found.definition, found.message());
                if !found.failed() {
                    self.note(&format!("{file}:{name}: {message}"));
                    continue;
                }
                let message = format!("{file}:{}: {name}: {message}", found.line);
                let mut defs = resolved.module.definitions.iter();
                if let Some(def) = defs.find(|def| def.name.text == *name) {
                    self.found(source, def, Kind::Error, message);
                }
            }
        }
    }

    fn helpers(&mut self) {
        self.uncalled();
        for helper in std::mem::take(&mut self.call_sites).finish() {
            let file = helper.target.module.display();
            let name = helper.target.definition.as_deref().unwrap_or_default();
            match &helper.outcome {
                HelperOutcome::Checked => {
                    self.note(&format!("{file}:{name}: checked at call sites"))
                }
                HelperOutcome::Unchecked if self.quiet => {}
                HelperOutcome::Unchecked => eprintln!(
                    "{file}:{}: warning: {}",
                    helper.line,
                    unchecked_helper(&helper)
                ),
                HelperOutcome::Failed(error) => {
                    let message = format!("{file}:{name}: {error}");
                    self.found.push(Found {
                        line: helper.line,
                        kind: Kind::Error,
                        message,
                        target: helper.target,
                    });
                }
            }
        }
    }

    /// Check the bodies that no checked definition expanded.
    fn uncalled(&mut self) {
        let project = self.project;
        let mut failed = vec![];
        for target in std::mem::take(&mut self.by_calls) {
            let Some(def) = project.definition(&target) else {
                continue;
            };
            if def.signature.is_empty() || self.call_sites.is_checked(&target) {
                continue;
            }
            let checked = project.check_uncalled(&target.module, def, &mut self.call_sites);
            match checked {
                Ok(None) => {}
                Ok(Some(_)) if self.quiet => {}
                Ok(Some(why)) => eprintln!(
                    "{}:{}: warning: {} was not checked: no function calls it, and it does not work for every type: {why}",
                    target.module.display(),
                    def.name.line + 1,
                    def.name.text,
                ),
                Err(error) => failed.push((target, def, error)),
            }
        }
        let known = self.found.iter().map(|found| &found.target);
        let known = known.chain(failed.iter().map(|(target, ..)| target));
        let broken: BTreeSet<_> = known.cloned().collect();
        for (target, def, error) in failed {
            // The error can be that of a helper which this one expands.
            let own = self.owner(&error).is_none_or(|(owner, _)| owner == target);
            let mut used = project.reachable(&target).into_iter();
            if own || !used.any(|used| used != target && broken.contains(&used)) {
                let label = format!("{}:{}", target.module.display(), def.name.text);
                self.found(
                    &target.module,
                    def,
                    Kind::Error,
                    format!("{label}: {error}"),
                );
            }
        }
    }

    /// The definition whose text has the error. A call expands the function it
    /// calls, so that can be another one than the definition being checked.
    fn owner(&self, message: &str) -> Option<(Target, usize)> {
        let (file, line, _) = errors::place(message)?;
        // A label can stand before the file.
        let file = file.rsplit(": ").next()?;
        let mut files = self.project.files.iter();
        let (file, resolved) = files.find(|(path, _)| path.display().to_string() == file)?;
        if !self.project.owns_source(file) {
            return None;
        }
        // The cases of a type are definitions without a body.
        let mut defs = resolved.module.definitions.iter().filter(|def| {
            def.name.line < line && (def.type_alias.is_some() || !def.body.is_empty())
        });
        let def = defs.next_back()?;
        Some((target(file, def), line))
    }

    /// The errors that do not follow from `first` or from each other, in the
    /// order of the source.
    fn independent(&self, first: &str) -> impl Iterator<Item = &Found> {
        let order: Vec<_> = self.project.check_order().iter().map(|(f, _)| *f).collect();
        let mut found: Vec<_> = self
            .found
            .iter()
            .map(|found| {
                let known = self.owner(&found.message);
                let (owner, line) = known.unwrap_or_else(|| (found.target.clone(), found.line));
                (found, owner, line)
            })
            .collect();
        found.sort_by_key(|(_, owner, line)| {
            (order.iter().position(|file| **file == owner.module), *line)
        });
        let broken: BTreeSet<_> = found.iter().map(|(_, owner, _)| owner.clone()).collect();
        let checked: BTreeSet<_> = found.iter().map(|(found, ..)| &found.target).collect();
        let stop = self.found.iter().find(|found| found.message == first);
        let stop = stop.map(|found| found.target.clone());
        let mut reported = BTreeSet::new();
        reported.extend(self.owner(first).map(|(owner, _)| owner).or(stop));
        let mut kept = vec![];
        for (found, owner, _) in &found {
            let target = &found.target;
            if reported.contains(owner) || owner != target && checked.contains(owner) {
                continue;
            }
            let follows = self.project.reachable(target).into_iter().any(|used| {
                used != *target
                    && used != *owner
                    && broken.contains(&used)
                    // Functions that call each other: the first one counts.
                    && (reported.contains(&used) || !self.project.reachable(&used).contains(target))
            });
            if !follows {
                reported.insert(owner.clone());
                kept.push(*found);
            }
        }
        kept.into_iter()
    }
}
