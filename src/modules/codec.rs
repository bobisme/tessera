//! Public codec derivation reads resolved type declarations only.
use super::{Definition, Fragment, Project, Target, aliases::type_paths, resolve::location};
use crate::products;
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

mod json;

pub const FORMAT: &str = "ordered-json/1";
pub const MAX_INPUT_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug, Serialize)]
pub(super) struct Request {
    pub site: Fragment,
    pub version: u32,
}

#[derive(Debug, Serialize)]
pub struct Schema {
    format: &'static str,
    version: u32,
    request: Site,
    #[serde(flatten)]
    ty: Type,
}

#[derive(Debug, Serialize)]
struct Site {
    module: PathBuf,
    span: Fragment,
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Type {
    Record {
        fields: Vec<Field>,
    },
    Tuple {
        elements: Vec<Type>,
    },
    Unit,
    Int,
    I64,
    U8,
    Bool,
    #[serde(rename = "f64")]
    Real,
    String,
}

#[derive(Debug, Serialize)]
struct Field {
    name: String,
    declaration: Site,
    #[serde(flatten)]
    ty: Type,
}

impl Schema {
    pub fn format(&self) -> &'static str {
        self.format
    }

    pub fn version(&self) -> u32 {
        self.version
    }

    pub fn layout(&self) -> String {
        self.ty.layout()
    }

    pub(super) fn revision_value(&self) -> String {
        format!("({}, {})", self.version, self.ty.witness())
    }
}

impl Type {
    fn witness(&self) -> String {
        match self {
            Self::Record { fields } => format!(
                "⟨{}⟩",
                fields
                    .iter()
                    .map(|field| format!("{}: {}", field.name, field.ty.witness()))
                    .collect::<Vec<_>>()
                    .join(" ∥ ")
            ),
            Self::Tuple { elements } => products::tuple(elements.iter().map(Self::witness)),
            Self::Unit => "()".into(),
            Self::Int => "0".into(),
            Self::I64 => "toI64(0)".into(),
            Self::U8 => "toU8(0)".into(),
            Self::Bool => "false".into(),
            Self::Real => "0.0".into(),
            Self::String => "\"\"".into(),
        }
    }

    fn layout(&self) -> String {
        match self {
            Self::Record { fields } => format!(
                "⟨{}⟩",
                fields
                    .iter()
                    .map(|f| format!("{}: {}", f.name, f.ty.layout()))
                    .collect::<Vec<_>>()
                    .join(" ∥ ")
            ),
            Self::Tuple { elements } => products::tuple(elements.iter().map(Self::layout)),
            Self::Unit => "Unit".into(),
            Self::Int => "Int".into(),
            Self::I64 => "I64".into(),
            Self::U8 => "U8".into(),
            Self::Bool => "Bool".into(),
            Self::Real => "F64".into(),
            Self::String => "String".into(),
        }
    }
}

fn fragment(owner: &Fragment, text: &str) -> Fragment {
    let start = text.as_ptr() as usize - owner.text.as_ptr() as usize;
    owner.part(start..start + text.len())
}

fn site(file: &Path, span: Fragment) -> Site {
    Site {
        module: file.to_owned(),
        span,
    }
}

pub(super) fn with_request(error: String, file: &Path, def: &Definition) -> String {
    match &def.codec {
        Some(request) => format!(
            "{error}\n{}: codec requested here",
            location(file, &request.site)
        ),
        None => error,
    }
}

impl Project {
    pub(super) fn derive_codecs(&self, file: &Path) -> Result<BTreeMap<String, Schema>, String> {
        self.files[file]
            .module
            .definitions
            .iter()
            .filter_map(|def| def.codec.as_ref().map(|request| (def, request)))
            .map(|(def, request)| {
                let ty = self
                    .codec_type(file, def)
                    .map_err(|error| with_request(error, file, def))?;
                Ok((
                    def.name.text.clone(),
                    Schema {
                        format: FORMAT,
                        version: request.version,
                        request: site(file, request.site.clone()),
                        ty,
                    },
                ))
            })
            .collect()
    }

    fn codec_type(&self, file: &Path, def: &Definition) -> Result<Type, String> {
        let at = location(file, &def.name);
        if !def.public {
            return Err(format!(
                "{at}: public codec requires a public record declaration"
            ));
        }
        check_representation(file, &def.name, def)?;
        let body = def.type_alias.as_ref().unwrap();
        self.validate_codec_visibility(file, body, &mut BTreeSet::new(), 0)?;
        let ty = self.derive_codec_node(file, body, 0, &mut 16_384)?;
        if !matches!(ty, Type::Record { .. }) {
            return Err(format!("{at}: public codec requires a record type"));
        }
        Ok(ty)
    }

    /// Check aliases even when they appear inside an unsupported type
    /// application. An opaque definition is checked without reading its body.
    fn validate_codec_visibility(
        &self,
        file: &Path,
        part: &Fragment,
        seen: &mut BTreeSet<Target>,
        depth: usize,
    ) -> Result<(), String> {
        if depth >= 32 {
            return Err(format!(
                "{}: codec type nesting is too deep",
                location(file, part)
            ));
        }
        let resolved = &self.files[file];
        for path in type_paths(part) {
            let head = &path[0];
            if crate::composite::scalars::is_secret_type_name(&head.text) {
                return Err(format!(
                    "{}: public codec cannot expose Secret",
                    location(file, head)
                ));
            }
            let Some(binding) = resolved.bindings.get(&head.text) else {
                continue;
            };
            let Some(reference) = self.resolve_reference(resolved, &path)? else {
                continue;
            };
            let at = location(file, &reference.site);
            if !binding.public {
                return Err(format!(
                    "{at}: public codec cannot expose a private type path"
                ));
            }
            let Some(def) = self.definition(&reference.target) else {
                return Err(format!("{at}: missing public field codec"));
            };
            check_representation(file, &reference.site, def)?;
            if let Some(body) = &def.type_alias
                && seen.insert(reference.target.clone())
            {
                self.validate_codec_visibility(&reference.target.module, body, seen, depth + 1)?;
            }
        }
        Ok(())
    }

    fn derive_codec_node(
        &self,
        file: &Path,
        part: &Fragment,
        depth: usize,
        remaining: &mut usize,
    ) -> Result<Type, String> {
        if depth >= 32 || *remaining == 0 {
            return Err(format!(
                "{}: codec schema exceeds depth or size limit",
                location(file, part)
            ));
        }
        *remaining -= 1;
        let text = part.text.as_str();
        let mut child = |text: &str| {
            self.derive_codec_node(file, &fragment(part, text.trim()), depth + 1, remaining)
        };
        // Declaration parsing has already checked the product syntax and labels.
        if let Some(record) = text.strip_prefix('⟨').and_then(|s| s.strip_suffix('⟩')) {
            let fields = products::split(record, '∥')
                .filter(|_| !record.trim().is_empty())
                .map(|field| {
                    let (name, ty) = field.split_once(':').ok_or("expected record label: type")?;
                    let name = name.trim();
                    Ok(Field {
                        name: name.into(),
                        declaration: site(file, fragment(part, name)),
                        ty: child(ty)?,
                    })
                })
                .collect::<Result<_, String>>()?;
            return Ok(Type::Record { fields });
        }
        if let Some(tuple) = text.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
            let mut elements = products::split(tuple, ',').collect::<Vec<_>>();
            if elements.len() == 1 && !elements[0].is_empty() {
                return child(elements[0]);
            }
            if elements.last() == Some(&"") {
                elements.pop();
            }
            return Ok(if elements.is_empty() {
                Type::Unit
            } else {
                Type::Tuple {
                    elements: elements.into_iter().map(child).collect::<Result<_, _>>()?,
                }
            });
        }
        let resolved = &self.files[file];
        let paths = type_paths(part);
        if let [path] = paths.as_slice()
            && resolved.bindings.contains_key(&path[0].text)
            && let Some(reference) = self.resolve_reference(resolved, path)?
            && reference.site.start == part.start
            && reference.site.end == part.end
            && let Some(body) = self
                .definition(&reference.target)
                .and_then(|def| def.type_alias.as_ref())
        {
            return self.derive_codec_node(&reference.target.module, body, depth + 1, remaining);
        }
        Ok(match text {
            "Int" => Type::Int,
            "I64" => Type::I64,
            "U8" => Type::U8,
            "Bool" => Type::Bool,
            "F64" => Type::Real,
            "String" => Type::String,
            "Unit" => Type::Unit,
            _ => {
                return Err(format!(
                    "{}: missing public field codec",
                    location(file, part)
                ));
            }
        })
    }
}

fn check_representation(file: &Path, at: &Fragment, def: &Definition) -> Result<(), String> {
    if let Some(variant) = &def.variant {
        let message = if variant.opaque {
            "opaque type requires an explicit public representation"
        } else {
            "missing public field codec for a nominal type"
        };
        return Err(format!("{}: {message}", location(file, at)));
    }
    Ok(())
}
