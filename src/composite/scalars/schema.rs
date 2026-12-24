//! Check ordered-json/1 schema primitives at concrete call sites.
use super::Kind;
include!("schema/codec.rs");
include!("schema/runtime.rs");

impl SchemaOp {
    pub(crate) fn named(name: &str) -> Option<Self> {
        Some(match name {
            "schemaWireVersion" => Self::WireVersion,
            "schemaParse" => Self::Parse,
            "schemaIngest" => Self::Ingest,
            "schemaPrint" => Self::Print,
            "schemaSameLayout" => Self::SameLayout,
            _ => return None,
        })
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::WireVersion => "schemaWireVersion",
            Self::Parse => "schemaParse",
            Self::Ingest => "schemaIngest",
            Self::Print => "schemaPrint",
            Self::SameLayout => "schemaSameLayout",
        }
    }

    pub(super) fn arity(self) -> usize {
        match self {
            Self::WireVersion => 1,
            _ => 2,
        }
    }

    pub(super) fn kind<'a>(
        self,
        input: &Kind,
        mut args: impl Iterator<Item = &'a Kind>,
    ) -> Result<Kind, std::string::String> {
        let output = if matches!(self, Self::WireVersion) {
            if input != &Kind::String {
                return Err("schema.wireVersion expects String input".into());
            }
            Kind::INT
        } else {
            // Workaround until bn-qlek5: the codecs cannot check 0..255.
            if has_u8(input) {
                return Err(
                    "std.schema does not support U8 fields yet; use Int for the field".into(),
                );
            }
            let row = revision_kind(input).ok_or("expected a record codec revision descriptor")?;
            let arg = args.next().expect("checked schema primitive arity");
            match self {
                Self::Parse | Self::Ingest if arg == &Kind::String => row,
                Self::Print if wire_kind(arg).as_ref() == Some(&row) => Kind::String,
                Self::SameLayout if revision_kind(arg).is_some() => return Ok(Kind::Bool),
                Self::Print => {
                    return Err(format!(
                        "schema.print expects value of type {row}, got {arg}"
                    ));
                }
                Self::Parse | Self::Ingest => return Err("schema input must be a String".into()),
                Self::SameLayout => {
                    return Err("expected a record codec revision descriptor".into());
                }
                Self::WireVersion => unreachable!(),
            }
        };
        Ok(Kind::result(output, Kind::String))
    }
}

fn has_u8(kind: &Kind) -> bool {
    match kind {
        Kind::U8 => true,
        Kind::Tuple(items) => items.iter().any(has_u8),
        Kind::Record(fields) => fields.iter().any(|(_, kind)| has_u8(kind)),
        _ => false,
    }
}

pub(super) fn revision_kind(input: &Kind) -> Option<Kind> {
    let Kind::Tuple(parts) = input else {
        return None;
    };
    let [Kind::Int(_), row @ Kind::Record(_)] = parts.as_ref() else {
        return None;
    };
    wire_kind(row)
}

/// Native builds compare the layouts of two revisions while they compile.
impl Layout for Kind {
    type Name = std::string::String;

    fn shape(&self) -> Shape<'_, Self> {
        match self {
            Self::Int(_) | Self::I64 => Shape::Int,
            Self::Real => Shape::Real,
            Self::Bool => Shape::Bool,
            Self::String => Shape::String,
            Self::Unit => Shape::Unit,
            Self::Tuple(items) => Shape::Tuple(items),
            Self::Record(fields) => Shape::Record(fields),
            _ => unreachable!("checked schema field type"),
        }
    }
}

fn wire_kind(kind: &Kind) -> Option<Kind> {
    normalize_layout(kind, 0, &mut 16_384)
}

// The witness's literal integer ranges are not part of the wire layout.
fn normalize_layout(kind: &Kind, depth: usize, remaining: &mut usize) -> Option<Kind> {
    if depth >= 32 {
        return None;
    }
    *remaining = remaining.checked_sub(1)?;
    let mut child = |kind| normalize_layout(kind, depth + 1, remaining);
    Some(match kind {
        Kind::Int(_) => Kind::INT,
        Kind::Record(fields) => Kind::Record(
            fields
                .iter()
                .map(|(name, value)| Some((name.clone(), child(value)?)))
                .collect::<Option<_>>()?,
        ),
        Kind::Tuple(items) => Kind::Tuple(items.iter().map(child).collect::<Option<_>>()?),
        Kind::I64 | Kind::Real | Kind::Unit | Kind::Bool | Kind::String => kind.clone(),
        _ => return None,
    })
}
