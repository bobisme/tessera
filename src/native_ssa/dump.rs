use super::*;
use crate::{SourceSpan, modules::Linked};
use std::{fmt, path::Path};

impl Origin {
    /// Map spans from the generated linked source to the authored files.
    /// Already-authored spans can be mixed into the call chain unchanged.
    pub(crate) fn from_linked(
        linked: &Linked,
        graph_slot: Option<usize>,
        operation: Option<SourceSpan>,
        inlined_at: Vec<SourceSpan>,
    ) -> Self {
        let authored = |span: SourceSpan| {
            if span.file.is_some() {
                return span;
            }
            linked
                .observation_span(&span)
                .or_else(|| linked.observation_fragment(span.line).cloned())
                .unwrap_or(span)
        };
        Self {
            graph_slot,
            operation: operation.map(authored),
            inlined_at: inlined_at.into_iter().map(authored).collect(),
        }
    }
}

impl Verified<'_> {
    /// Use `source_root` to keep spans relative to the authored workspace.
    pub(crate) fn dump(&self, source_root: Option<&Path>) -> String {
        Dump {
            module: self,
            source_root,
        }
        .to_string()
    }
}

struct Dump<'a> {
    module: &'a Module,
    source_root: Option<&'a Path>,
}

impl fmt::Display for Dump<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, origin) in self.module.origins.iter().enumerate() {
            write!(f, "{}", OriginId(index))?;
            if let Some(slot) = origin.graph_slot {
                write!(f, " graph=%{slot}")?;
            }
            if let Some(operation) = &origin.operation {
                f.write_str(" operation=")?;
                self.span(f, operation)?;
            }
            for call in &origin.inlined_at {
                f.write_str(" inlined-at=")?;
                self.span(f, call)?;
            }
            writeln!(f)?;
        }
        for (index, site) in self.module.failure_sites.iter().enumerate() {
            write!(f, "{} {} ", SiteId(index), site.class.as_str())?;
            quoted(f, &site.operation)?;
            if let Some(origin) = site.origin {
                write!(f, " @{origin}")?;
            }
            if let Some(message) = &site.message {
                f.write_str(" message=")?;
                quoted(f, message)?;
            }
            writeln!(f)?;
        }
        for (index, function) in self.module.functions.iter().enumerate() {
            write!(f, "{} ", FunctionId(index))?;
            quoted(f, &function.name)?;
            f.write_str("(")?;
            list(f, &function.signature.params)?;
            f.write_str(") -> (")?;
            list(f, &function.signature.results)?;
            f.write_str(")")?;
            if !function.signature.effects.is_empty() {
                f.write_str(" effects(")?;
                list(
                    f,
                    function
                        .signature
                        .effects
                        .iter()
                        .map(|effect| effect.name()),
                )?;
                f.write_str(")")?;
            }
            if function.signature.can_fail {
                f.write_str(" can-fail")?;
            }
            if let Some(body) = &function.body {
                writeln!(f, " {{")?;
                for (block_index, block) in body.blocks.iter().enumerate() {
                    write!(f, "{}(", BlockId(FunctionId(index), block_index))?;
                    definitions(f, body, &block.params)?;
                    f.write_str("):")?;
                    metadata(f, &block.metadata)?;
                    writeln!(f)?;
                    for instruction in &block.instructions {
                        f.write_str("  ")?;
                        if !instruction.results.is_empty() {
                            definitions(f, body, &instruction.results)?;
                            f.write_str(" = ")?;
                        }
                        op(f, &instruction.op)?;
                        metadata(f, &instruction.metadata)?;
                        writeln!(f)?;
                    }
                    let exit = block.exit.as_ref().expect("verified block");
                    f.write_str("  ")?;
                    term(f, &exit.term)?;
                    metadata(f, &exit.metadata)?;
                    writeln!(f)?;
                }
                writeln!(f, "}}")?;
            } else {
                writeln!(f, " extern")?;
            }
        }
        Ok(())
    }
}

impl Dump<'_> {
    fn span(&self, f: &mut fmt::Formatter<'_>, span: &SourceSpan) -> fmt::Result {
        if let Some(file) = &span.file {
            let path = self
                .source_root
                .and_then(|root| file.strip_prefix(root).ok())
                .unwrap_or(file);
            quoted(f, &path.to_string_lossy())?;
        } else {
            f.write_str("<source>")?;
        }
        write!(f, ":{}:{}..{}", span.line, span.start, span.end)
    }
}

fn quoted(f: &mut fmt::Formatter<'_>, text: &str) -> fmt::Result {
    f.write_str(&serde_json::to_string(text).map_err(|_| fmt::Error)?)
}

fn list(
    f: &mut fmt::Formatter<'_>,
    items: impl IntoIterator<Item = impl fmt::Display>,
) -> fmt::Result {
    for (index, item) in items.into_iter().enumerate() {
        if index != 0 {
            f.write_str(", ")?;
        }
        write!(f, "{item}")?;
    }
    Ok(())
}

fn definitions(f: &mut fmt::Formatter<'_>, body: &Body, values: &[ValueId]) -> fmt::Result {
    for (index, value) in values.iter().enumerate() {
        if index != 0 {
            f.write_str(", ")?;
        }
        write!(f, "{value}: {}", body.value_types[value.1])?;
    }
    Ok(())
}

fn metadata(f: &mut fmt::Formatter<'_>, metadata: &Metadata) -> fmt::Result {
    if let Some(origin) = metadata.origin {
        write!(f, " @{origin}")?;
    }
    if let Some(reason) = &metadata.reason {
        f.write_str(" reason=")?;
        quoted(f, reason)?;
    }
    Ok(())
}

fn op(f: &mut fmt::Formatter<'_>, op: &Op) -> fmt::Result {
    match op {
        Op::Const(Constant::I64(value)) => write!(f, "const {value}"),
        Op::Const(Constant::F32(bits)) => write!(f, "const f32:0x{bits:08x}"),
        Op::Const(Constant::F64(bits)) => write!(f, "const f64:0x{bits:016x}"),
        Op::Const(Constant::Bool(value)) => write!(f, "const {value}"),
        Op::Padding(scalar) => write!(f, "padding {}", scalar.name()),
        Op::EmptyText => f.write_str("empty.text"),
        Op::EmptySpan => f.write_str("empty.span"),
        Op::EmptyRows => f.write_str("empty.rows"),
        Op::EmptyOwner(ty) => write!(f, "empty.owner {ty}"),
        Op::EmptyBytes => f.write_str("empty.bytes"),
        Op::Text(text) => {
            f.write_str("text ")?;
            quoted(f, text)
        }
        Op::Bytes(bytes) => {
            f.write_str("bytes [")?;
            list(f, bytes.iter())?;
            f.write_str("]")
        }
        Op::Checked(math, lhs, rhs) => write!(f, "checked.{} {lhs}, {rhs}", math.name()),
        Op::CheckedExp(value) => write!(f, "checked.exp {value}"),
        Op::CheckedLog(value) => write!(f, "checked.log {value}"),
        Op::CheckedSqrt(value) => write!(f, "checked.sqrt {value}"),
        Op::CheckedHypot(lhs, rhs) => write!(f, "checked.hypot {lhs}, {rhs}"),
        Op::SignBit(value) => write!(f, "sign.bit {value}"),
        Op::I64ToF64(value) => write!(f, "i64.to_f64 {value}"),
        Op::I64ToF32(value) => write!(f, "i64.to_f32 {value}"),
        Op::F32ToF64(value) => write!(f, "f32.to_f64 {value}"),
        Op::CheckedF64ToF32(value) => write!(f, "checked.f64_to_f32 {value}"),
        Op::CheckedFloatToI64(value) => write!(f, "checked.float_to_i64 {value}"),
        Op::WrapAdd(lhs, rhs) => write!(f, "wrap.add {lhs}, {rhs}"),
        Op::WrapSub(lhs, rhs) => write!(f, "wrap.sub {lhs}, {rhs}"),
        Op::WrapMul(lhs, rhs) => write!(f, "wrap.mul {lhs}, {rhs}"),
        Op::Compare(cmp, lhs, rhs) => write!(f, "cmp.{} {lhs}, {rhs}", cmp.name()),
        Op::Select(cond, yes, no) => write!(f, "select {cond}, {yes}, {no}"),
        Op::Len(buffer) => write!(f, "len {buffer}"),
        Op::Load(buffer, index) => write!(f, "load {buffer}[{index}]"),
        Op::Store(buffer, index, value) => write!(f, "store {buffer}[{index}], {value}"),
        Op::Call(callee, args) => {
            write!(f, "call {callee}(")?;
            list(f, args)?;
            f.write_str(")")
        }
    }
}

fn term(f: &mut fmt::Formatter<'_>, term: &Terminator) -> fmt::Result {
    match term {
        Terminator::Jump(target) => {
            f.write_str("jump ")?;
            edge(f, target)
        }
        Terminator::Branch(cond, yes, no) => {
            write!(f, "branch {cond}, ")?;
            edge(f, yes)?;
            f.write_str(", ")?;
            edge(f, no)
        }
        Terminator::TryCall {
            callee,
            args,
            success,
            cleanup,
            sites,
        } => {
            write!(f, "try.call {callee}(")?;
            list(f, args)?;
            write!(f, ") then {success} else ")?;
            if let Some(sites) = sites {
                write!(f, "rename {}+{} to {}, ", sites.from, sites.count, sites.to)?;
            }
            match cleanup {
                Some(cleanup) => {
                    f.write_str("cleanup ")?;
                    edge(f, cleanup)
                }
                None => f.write_str("propagate"),
            }
        }
        Terminator::Return(results) => {
            f.write_str("return (")?;
            list(f, results)?;
            f.write_str(")")
        }
        Terminator::Fail { site, lane } => {
            write!(f, "fail {site}")?;
            if let Some(lane) = lane {
                write!(f, ", lane={lane}")?;
            }
            Ok(())
        }
        Terminator::FailLanes { site, lanes } => {
            write!(f, "fail {site}, lanes=(")?;
            list(f, lanes)?;
            f.write_str(")")
        }
        Terminator::Unwind {
            site,
            lanes,
            cleanup,
        } => {
            write!(f, "unwind {site}, lanes=(")?;
            list(f, lanes)?;
            f.write_str("), cleanup ")?;
            edge(f, cleanup)
        }
        Terminator::Resume => f.write_str("resume"),
    }
}

fn edge(f: &mut fmt::Formatter<'_>, edge: &Edge) -> fmt::Result {
    write!(f, "{}(", edge.target)?;
    list(f, &edge.args)?;
    f.write_str(")")
}
