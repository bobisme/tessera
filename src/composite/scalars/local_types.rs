//! The check of types that a body states (bn-zgbo8).
//!
//! The linker takes these types out of the text (`modules::local_types`), so
//! a program has the same steps with and without them. Here they complete the
//! type of a value that leaves a part open, such as `[]` or `None()`, let a
//! literal be an F64, F32, I64 or U8, and are compared with what was inferred.
use super::{Kind, ScalarOp, Step, TypeNames, collection_contexts, sized};
use crate::{
    modules::local_types::{Role, shown, subject},
    products::{self, Layout},
};

/// A type stated for a value, with the slots of that value.
pub(crate) struct Stated {
    pub name: String,
    pub role: Role,
    pub ty: String,
    /// As in the source, where it can be an alias.
    pub written: String,
    pub line: usize,
    /// The calls around it, for the message.
    pub calls: Vec<usize>,
    pub layout: Layout<usize>,
}

struct Checked {
    stated: Stated,
    expected: Layout<Kind>,
    /// The same with Int for every number.
    whole: Layout<Kind>,
}

/// The stated types of one program.
pub(super) struct LocalTypes {
    types: Vec<Checked>,
    /// Each slot with a stated type of its own, by slot.
    slots: Vec<(usize, Kind)>,
    /// Those that are a whole value. As on a constant, a literal inside a
    /// tuple does not become an F64 or F32.
    whole: std::collections::HashSet<usize>,
    /// Whether the types only find what is wrong with a refused program.
    explains: bool,
}

/// A name in a type that only a signature can give a meaning.
fn signature_name(ty: &str, names: &TypeNames) -> Option<String> {
    let tokens = crate::source::scan(ty).tokens;
    let word = |at: usize| tokens.get(at).map_or("", |token| &ty[token.span.clone()]);
    (0..tokens.len())
        .find(|&at| {
            word(at).starts_with(|c: char| c.is_lowercase())
                && word(at + 1) != ":"
                && names.get(word(at)).is_none()
        })
        .map(|at| word(at).to_owned())
}

/// Whether a type leaves nothing open, so that a value can have it without a
/// call. A function is not a value.
pub(crate) fn concrete(ty: &str, names: &TypeNames) -> bool {
    let open = |token: &crate::source::Token| &ty[token.span.clone()] == "_";
    signature_name(ty, names).is_none()
        && !crate::source::scan(ty).tokens.iter().any(open)
        && products::parse_type_with_unit(ty, true)
            .is_ok_and(|ty| Kind::from_layout(&ty, |leaf| Kind::parse_at(leaf, names)).is_some())
}

fn with_int(ty: &str) -> String {
    let mut text = String::new();
    let mut from = 0;
    for token in crate::source::scan(ty).tokens {
        if matches!(&ty[token.span.clone()], "F64" | "F32" | "I64" | "U8") {
            text += &ty[from..token.span.start];
            text += "Int";
            from = token.span.end;
        }
    }
    text + &ty[from..]
}

impl LocalTypes {
    pub(super) fn new(
        stated: Vec<Stated>,
        names: &TypeNames,
        explains: bool,
    ) -> Result<Self, String> {
        let mut found = Self {
            types: vec![],
            slots: vec![],
            whole: Default::default(),
            explains,
        };
        for stated in stated {
            let (line, ty) = (stated.line, &stated.ty);
            let subject = subject(stated.role, &stated.name);
            // bn-j8f6m
            if let Some(name) = signature_name(ty, names) {
                return Err(format!(
                    "line {line}: the type of {subject} uses '{name}', which is not a type; a length or type parameter of the signature cannot be used here, so write '_' for a length, or leave the type out"
                ));
            }
            let parse = |ty: &str| {
                products::parse_type_with_unit(ty, true)
                    .map_err(|error| format!("line {line}: the type of {subject}: {error}"))?
                    .try_map(&mut |leaf| {
                        Kind::parse_at(leaf, names).ok_or_else(|| {
                            format!("line {line}: the type of {subject} is unknown or unsupported here: '{leaf}'")
                        })
                    })
            };
            let expected = parse(ty)?;
            let whole = parse(&with_int(ty))?;
            found.whole.extend(stated.layout.leaf());
            let slots = &mut found.slots;
            stated.layout.matches_subtrees(&expected, &mut |id, ty| {
                let kind = Kind::from_layout(ty, |kind| Some(kind.clone()));
                slots.extend(kind.map(|kind| (*id, kind)));
                true
            });
            found.types.push(Checked {
                stated,
                expected,
                whole,
            });
        }
        found.slots.sort_by_key(|(id, _)| *id);
        Ok(found)
    }

    /// The type of the value at `id`, if one is stated.
    fn of(&self, id: usize) -> Option<&Kind> {
        let at = self.slots.partition_point(|(slot, _)| *slot < id);
        let (slot, kind) = self.slots.get(at)?;
        (*slot == id).then_some(kind)
    }

    /// Let these types complete what the readers of a value say about it. What
    /// they say is kept where it is as exact.
    pub(super) fn complete(
        &self,
        steps: &[Step],
        hints: &mut Vec<Option<Kind>>,
        given: Vec<Option<Kind>>,
        names: &TypeNames,
    ) {
        if self.slots.is_empty() || self.explains {
            return;
        }
        let mut stated = given;
        for (id, kind) in &self.slots {
            let exact = hints[*id]
                .as_ref()
                .is_some_and(|hint| kind.accepts(hint) && !hint.has_unresolved_component());
            if !exact {
                stated[*id] = Some(kind.clone());
            }
        }
        collection_contexts(steps, 0..steps.len(), &mut stated, names);
        *hints = stated;
    }

    /// A value whose first name states its type counts as having one name:
    /// `x : I64 ← 3` is an I64 for `y ← x` too, but in `n ← 3` and
    /// `m : I64 ← n` the literal is an Int.
    pub(super) fn first_names(&self, names: &[(String, usize, usize)], named: &mut [usize]) {
        let mut seen = std::collections::HashSet::new();
        for (name, line, id) in names {
            if !seen.insert(id) || named[*id] < 2 {
                continue;
            }
            let states = self.types.iter().any(|Checked { stated, .. }| {
                stated.role != Role::Result
                    && stated.line == *line
                    && stated.name == *name
                    && stated.layout.leaf() == Some(id)
            });
            if states {
                named[*id] = 1;
            }
        }
    }

    /// A literal with one name takes the type stated for it, however often
    /// that name is used. `named` counts the names of each slot.
    pub(super) fn literals(&self, steps: &[Step], named: &[usize], uses: &mut [usize]) {
        for (id, kind) in &self.slots {
            let literal = id
                .checked_sub(1)
                .is_some_and(|step| matches!(steps[step].op, ScalarOp::Constant(..)));
            if literal
                && self.whole.contains(id)
                && matches!(kind, Kind::F32 | Kind::Real)
                && named[*id] <= 1
            {
                uses[*id] = 1;
            }
        }
    }

    /// Give the value at `id`, which was just inferred, the stated type where
    /// a signature would.
    pub(super) fn settle(
        &self,
        id: usize,
        named: &[usize],
        uses: &[usize],
        steps: &mut [Step],
        slots: &mut [Kind],
    ) -> Result<(), String> {
        match self.of(id).filter(|_| self.whole.contains(&id)) {
            Some(Kind::F32) if named[id] <= 1 => super::specialize_f32(id, uses, steps, slots)?,
            Some(Kind::Real) if named[id] <= 1 => {
                super::specialize_real_literal(id, uses, steps, slots);
            }
            _ => {}
        }
        Ok(())
    }

    /// The same for an I64 or a U8.
    pub(super) fn settle_sized(
        &self,
        id: usize,
        named: &[usize],
        program: sized::Program<'_>,
        slots: &mut [Kind],
    ) {
        if let Some(kind) = self.of(id)
            && named[id] <= 1
        {
            program.declared(id, kind, slots);
        }
    }

    /// The first stated type that differs from the inferred one, among values
    /// whose types are known.
    pub(super) fn mismatch(&self, steps: &[Step], slots: &[Kind]) -> Option<String> {
        self.types.iter().find_map(|checked| {
            let stated = &checked.stated;
            let mut known = true;
            let mut compare = |types: &Layout<Kind>, agrees: fn(&Kind, &Kind) -> bool| {
                stated.layout.matches_subtrees(types, &mut |id, ty| {
                    let expected = Kind::from_layout(ty, |kind| Some(kind.clone()));
                    let Some(actual) = slots.get(*id) else {
                        known = false;
                        return true;
                    };
                    expected.is_some_and(|expected| agrees(&expected, actual))
                })
            };
            let same = compare(&checked.expected, |expected, actual| {
                expected.takes(actual) && expected.proved_by(actual) == *expected
            });
            // A literal is an Int if its type does not help.
            let literal = |expected: &Kind, actual: &Kind| {
                !actual.to_string().contains("F64") && expected.takes(&actual.plain())
            };
            if same || self.explains && compare(&checked.whole, literal) || !known {
                return None;
            }
            let mut typed = true;
            stated
                .layout
                .matches_subtrees(&stated.layout, &mut |id, _| {
                    typed &= *id < slots.len();
                    true
                });
            if !typed {
                return None;
            }
            let inferred = stated.layout.label(&|id| slots[*id].to_string());
            let note = stated.layout.leaf().and_then(|id| {
                let step = id.checked_sub(1).map(|step| &steps[step].op);
                let value = match step {
                    Some(ScalarOp::Constant(super::Scalar::Int(value), _))
                        if !value
                            .word_or_error()
                            .is_ok_and(|value| u8::try_from(value).is_ok())
                            && checked.expected.leaf() == Some(&Kind::U8) =>
                    {
                        value.to_string()
                    }
                    _ => "…".into(),
                };
                sized::conversion(checked.expected.leaf()?, &slots[*id], &value)
            });
            Some(format!(
                "line {}: {} is declared {}, but {} {inferred}{}{}",
                stated.line,
                subject(stated.role, &stated.name),
                shown(&stated.written, &stated.ty),
                match stated.role {
                    Role::Value => "its value is",
                    Role::Parameter => "it gets",
                    Role::Result => "it is",
                },
                note.unwrap_or_default(),
                crate::parser::call_note(&stated.calls, stated.line),
            ))
        })
    }
}
