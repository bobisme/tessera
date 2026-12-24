//! Declaration-local kind constraints and per-invocation substitutions.
use std::{collections::BTreeMap, convert::Infallible, fmt};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Type,
    Nat,
    Identity,
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

#[derive(Default)]
pub(crate) struct Scope(BTreeMap<String, (Kind, String)>);

impl Scope {
    pub(crate) fn use_symbol(
        &mut self,
        name: &str,
        kind: Kind,
        origin: String,
        input: bool,
    ) -> Result<(), String> {
        if let Some((previous, first)) = self.0.get(name) {
            if *previous != kind {
                return Err(format!(
                    "symbol '{name}' has kind {previous} in {first}, but {origin} requires {kind}"
                ));
            }
        } else if input {
            self.0.insert(name.into(), (kind, origin));
        } else {
            return Err(if kind == Kind::Nat {
                format!("unbound output dimension '{name}'")
            } else {
                format!("unbound output symbol '{name}' of kind {kind} in {origin}")
            });
        }
        Ok(())
    }
}

#[derive(Clone)]
pub(crate) enum Term<T, N, I> {
    Type(T),
    Nat(N),
    Identity(I),
}

pub(crate) struct Substitution<T, N, I, O>(BTreeMap<String, (Term<T, N, I>, O)>);

pub(crate) type Extents<N, O> = Substitution<Infallible, N, Infallible, O>;

impl<T, N, I, O> Default for Substitution<T, N, I, O> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

impl<T, N, I, O> Substitution<T, N, I, O> {
    pub(crate) fn get(&self, name: &str) -> Option<&(Term<T, N, I>, O)> {
        self.0.get(name)
    }

    pub(crate) fn bind(&mut self, name: &str, term: Term<T, N, I>, origin: O) {
        let previous = self.0.insert(name.into(), (term, origin));
        debug_assert!(previous.is_none(), "a binding must keep its first witness");
    }

    /// Change what a name stands for, for a caller that knows why it may.
    pub(crate) fn replace(&mut self, name: &str, term: Term<T, N, I>, origin: O) {
        self.0.insert(name.into(), (term, origin));
    }
}

impl<N, O> Extents<N, O> {
    pub(crate) fn extent(&self, name: &str) -> Option<(&N, &O)> {
        self.get(name).map(|(term, origin)| match term {
            Term::Nat(extent) => (extent, origin),
            Term::Type(never) | Term::Identity(never) => match *never {},
        })
    }

    pub(crate) fn extents(&self) -> impl Iterator<Item = (&str, &N)> {
        self.0.iter().map(|(name, (term, _))| match term {
            Term::Nat(extent) => (name.as_str(), extent),
            Term::Type(never) | Term::Identity(never) => match *never {},
        })
    }
}
