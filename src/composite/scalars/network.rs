use super::integer::Integer;
use super::{IoError, Kind, Nominal, Scalar};
use crate::modules::variants::LinkedTypes;
use crate::modules::{
    EffectBindings, NetworkOp, ProviderError, SocketDeadline, SocketOwner, SocketWait,
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
};

impl Kind {
    pub(super) fn has_net_handle(&self, types: &LinkedTypes) -> bool {
        self.contains_resource(types, |kind| matches!(kind, Self::NetHandle))
    }

    /// Whether a value of this kind names something that has to be closed,
    /// joined or used up, anywhere inside it.
    pub(super) fn owns_beyond_memory(&self, types: &LinkedTypes) -> bool {
        self.contains_resource(types, |kind| {
            matches!(
                kind,
                Self::Task(_)
                    | Self::Sender(_)
                    | Self::Receiver(_)
                    | Self::OwnedFile
                    | Self::NetHandle
                    | Self::Stream(..)
                    | Self::Branded(..)
            )
        })
    }

    pub(super) fn contains_resource(
        &self,
        types: &LinkedTypes,
        test: impl Fn(&Kind) -> bool,
    ) -> bool {
        Resources::new(types, test).contains(self)
    }
}

/// Which types can hold a resource. Each variant type is expanded once.
pub(super) struct Resources<'a, F> {
    types: &'a LinkedTypes,
    test: F,
    known: RefCell<BTreeMap<Nominal, bool>>,
}

impl<'a, F: Fn(&Kind) -> bool> Resources<'a, F> {
    pub(super) fn new(types: &'a LinkedTypes, test: F) -> Self {
        Self {
            types,
            test,
            known: RefCell::default(),
        }
    }

    pub(super) fn contains(&self, kind: &Kind) -> bool {
        self.visit(kind, &mut BTreeSet::new())
    }

    fn visit(&self, kind: &Kind, seen: &mut BTreeSet<Nominal>) -> bool {
        if (self.test)(kind) {
            return true;
        }
        match kind {
            Kind::Seq(item)
            | Kind::Dense(item, _)
            | Kind::Set(item)
            | Kind::Secret(item)
            | Kind::Branded(_, _, item)
            | Kind::Option(item) => self.visit(item, seen),
            Kind::Map(first, second)
            | Kind::Result(first, second)
            | Kind::Transition(first, second)
            | Kind::Stream(first, second) => self.visit(first, seen) || self.visit(second, seen),
            Kind::Tuple(items) => items.iter().any(|item| self.visit(item, seen)),
            Kind::Record(fields) => fields.iter().any(|(_, field)| self.visit(field, seen)),
            Kind::ErrorSet(members) => members
                .iter()
                .any(|member| self.visit(&Kind::Nominal(member.clone()), seen)),
            Kind::Nominal(nominal) | Kind::Applied(nominal, _) => {
                if let Kind::Applied(_, args) = kind
                    && args.iter().any(|arg| self.visit(arg, seen))
                {
                    return true;
                }
                // The arguments hold no resource, so the answer depends only
                // on the declaration. Inside another type it can be cut short
                // by a cycle, and must not be kept.
                if !seen.is_empty() {
                    return self.payloads(nominal, kind, seen);
                }
                if let Some(known) = self.known.borrow().get(nominal) {
                    return *known;
                }
                let found = self.payloads(nominal, kind, seen);
                seen.clear();
                self.known.borrow_mut().insert(nominal.clone(), found);
                found
            }
            _ => false,
        }
    }

    fn payloads(&self, nominal: &Nominal, kind: &Kind, seen: &mut BTreeSet<Nominal>) -> bool {
        let types = self.types;
        seen.insert(nominal.clone())
            && types.cases.get(nominal).into_iter().flatten().any(|case| {
                case.payload_kinds(kind, &types.names)
                    .is_ok_and(|payload| payload.iter().any(|kind| self.visit(kind, seen)))
            })
    }
}

impl NetworkOp {
    pub(super) fn kind<'a>(self, args: impl Iterator<Item = &'a Kind>) -> Result<Kind, String> {
        use Kind::{Bytes, NetHandle, String, Unit};
        const INT: Kind = Kind::INT;
        let record = |fields: &[(&str, Kind)]| {
            Kind::Record(
                fields
                    .iter()
                    .map(|(name, kind)| ((*name).into(), kind.clone()))
                    .collect(),
            )
        };
        let (inputs, output): (&[_], _) = match self {
            Self::Resolve => (&[String, INT], Kind::seq(String)),
            Self::Connect | Self::Listen => (&[String], NetHandle),
            Self::Accept => (&[NetHandle], NetHandle),
            Self::Read => (&[NetHandle, INT], Bytes),
            Self::Write => (&[NetHandle, Bytes], Unit),
            Self::Close => (&[NetHandle], Unit),
            Self::HttpGet => (&[String, INT], record(&[("status", INT), ("body", Bytes)])),
            Self::Receive => (
                &[NetHandle, INT],
                record(&[
                    ("method", String),
                    ("target", String),
                    ("body", Bytes),
                    ("reply", NetHandle),
                ]),
            ),
            Self::Respond => (&[NetHandle, INT, Bytes], Unit),
        };
        for (actual, expected) in args.zip(inputs) {
            actual.require_public(self.name())?;
            if !expected.accepts(actual) {
                return Err(format!("{} expects {expected}, got {actual}", self.name()));
            }
        }
        Ok(Kind::result(output, Kind::IoError))
    }

    pub(super) fn apply(
        self,
        args: [&Scalar; 3],
        bindings: &mut EffectBindings<'_>,
        owner: SocketOwner,
        deadline: Option<&SocketDeadline>,
        again: bool,
    ) -> Result<Result<Scalar, SocketWait>, ProviderError> {
        let capability = self.capability().expect("effectful network operation");
        bindings.network_call(capability, owner, deadline, again, |network| {
            Ok(match (self, args) {
                (Self::Resolve, [Scalar::String(host), Scalar::Int(port), _]) => Scalar::Seq(
                    network
                        .resolve(host, one_word(port, IoError::InvalidName)?)?
                        .into_iter()
                        .map(|endpoint| Scalar::String(endpoint.to_string().into()))
                        .collect(),
                ),
                (Self::Connect, [Scalar::String(address), ..]) => {
                    Scalar::NetHandle(network.connect(address)?)
                }
                (Self::Listen, [Scalar::String(address), ..]) => {
                    Scalar::NetHandle(network.listen(address)?)
                }
                (Self::Accept, [Scalar::NetHandle(handle), ..]) => {
                    Scalar::NetHandle(network.accept(*handle)?)
                }
                (Self::Read, [Scalar::NetHandle(handle), Scalar::Int(limit), _]) => Scalar::Bytes(
                    network
                        .read(*handle, one_word(limit, IoError::InvalidLimit)?)?
                        .into(),
                ),
                (Self::Write, [Scalar::NetHandle(handle), Scalar::Bytes(bytes), _]) => {
                    network.write(*handle, bytes)?;
                    Scalar::Unit
                }
                (Self::Close, [Scalar::NetHandle(handle), ..]) => {
                    network.close(*handle)?;
                    Scalar::Unit
                }
                (Self::HttpGet, [Scalar::String(url), Scalar::Int(limit), _]) => {
                    let response = network.get(url, one_word(limit, IoError::InvalidLimit)?)?;
                    Scalar::Record(
                        [
                            ("status".into(), Scalar::int(response.status.into())),
                            ("body".into(), Scalar::Bytes(response.body.into())),
                        ]
                        .into(),
                    )
                }
                (Self::Receive, [Scalar::NetHandle(handle), Scalar::Int(limit), _]) => {
                    let (request, reply) =
                        network.receive(*handle, one_word(limit, IoError::InvalidLimit)?)?;
                    Scalar::Record(
                        [
                            ("method".into(), Scalar::String(request.method.into())),
                            ("target".into(), Scalar::String(request.target.into())),
                            ("body".into(), Scalar::Bytes(request.body.into())),
                            ("reply".into(), Scalar::NetHandle(reply)),
                        ]
                        .into(),
                    )
                }
                (
                    Self::Respond,
                    [
                        Scalar::NetHandle(handle),
                        Scalar::Int(status),
                        Scalar::Bytes(bytes),
                    ],
                ) => {
                    network.respond(*handle, one_word(status, IoError::Protocol)?, bytes)?;
                    Scalar::Unit
                }
                _ => unreachable!("checked network operation"),
            })
        })
    }
}

/// A larger number gets the error of any other number that is out of range.
fn one_word(value: &Integer, error: IoError) -> Result<i64, IoError> {
    value.word_or_error().map_err(|_| error)
}
