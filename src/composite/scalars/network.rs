use super::{Kind, Nominal, Scalar};
use crate::modules::variants::LinkedTypes;
use crate::modules::{EffectBindings, NetworkOp, ProviderError, SocketDeadline, SocketOwner};
use std::collections::BTreeSet;

impl Kind {
    pub(super) fn has_net_handle(&self, types: &LinkedTypes) -> bool {
        fn visit(kind: &Kind, types: &LinkedTypes, seen: &mut BTreeSet<Nominal>) -> bool {
            match kind {
                Kind::NetHandle => true,
                Kind::Seq(item)
                | Kind::Dense(item, _)
                | Kind::Set(item)
                | Kind::Secret(item)
                | Kind::Option(item)
                | Kind::Transition(item) => visit(item, types, seen),
                Kind::Map(first, second)
                | Kind::Result(first, second)
                | Kind::Stream(first, second) => {
                    visit(first, types, seen) || visit(second, types, seen)
                }
                Kind::Tuple(items) => items.iter().any(|item| visit(item, types, seen)),
                Kind::Record(fields) => fields.iter().any(|(_, field)| visit(field, types, seen)),
                Kind::Nominal(nominal) | Kind::Applied(nominal, _) => {
                    if let Kind::Applied(_, args) = kind
                        && args.iter().any(|arg| visit(arg, types, seen))
                    {
                        return true;
                    }
                    seen.insert(nominal.clone())
                        && types.cases.get(nominal).into_iter().flatten().any(|case| {
                            case.payload_kinds(kind, &types.names).is_ok_and(|payload| {
                                payload.iter().any(|kind| visit(kind, types, seen))
                            })
                        })
                }
                _ => false,
            }
        }
        visit(self, types, &mut BTreeSet::new())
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
    ) -> Result<Scalar, ProviderError> {
        let capability = self.capability().expect("effectful network operation");
        bindings.network_call(capability, owner, deadline, |network| {
            Ok(match (self, args) {
                (Self::Resolve, [Scalar::String(host), Scalar::Int(port), _]) => Scalar::Seq(
                    network
                        .resolve(host, *port)?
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
                (Self::Read, [Scalar::NetHandle(handle), Scalar::Int(limit), _]) => {
                    Scalar::Bytes(network.read(*handle, *limit)?.into())
                }
                (Self::Write, [Scalar::NetHandle(handle), Scalar::Bytes(bytes), _]) => {
                    network.write(*handle, bytes)?;
                    Scalar::Unit
                }
                (Self::Close, [Scalar::NetHandle(handle), ..]) => {
                    network.close(*handle)?;
                    Scalar::Unit
                }
                (Self::HttpGet, [Scalar::String(url), Scalar::Int(limit), _]) => {
                    let response = network.get(url, *limit)?;
                    Scalar::Record(
                        [
                            ("status".into(), Scalar::Int(response.status.into())),
                            ("body".into(), Scalar::Bytes(response.body.into())),
                        ]
                        .into(),
                    )
                }
                (Self::Receive, [Scalar::NetHandle(handle), Scalar::Int(limit), _]) => {
                    let (request, reply) = network.receive(*handle, *limit)?;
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
                    network.respond(*handle, *status, bytes)?;
                    Scalar::Unit
                }
                _ => unreachable!("checked network operation"),
            })
        })
    }
}
