use super::runtime::Opaque;
use super::{Kind, Scalar};
use crate::ExecutionFailure;
use crate::crypto::{self, EntropyError};
use crate::modules::{CryptoOp, EffectBindings};

impl CryptoOp {
    pub(super) fn kind(
        self,
        first: &Kind,
        second: Option<&Kind>,
        third: Option<&Kind>,
    ) -> Result<Kind, String> {
        let secret_bytes = Kind::Secret(Kind::Bytes.into());
        let result = |kind| Kind::result(kind, Kind::EntropyError);
        let key = || result(Kind::SigningKey);
        Ok(match (self, first, second, third) {
            (Self::SecureBytes, Kind::Int(_), None, None) => result(secret_bytes),
            (Self::GenerateSigningKey, _, None, None) => key(),
            (Self::EntropyStatus, request, None, None) if *request == result(secret_bytes) => {
                result(Kind::Unit)
            }
            (Self::PublicKey, request, None, None) if *request == key() => result(Kind::Bytes),
            (Self::Sign, request, Some(Kind::Bytes), None) if *request == key() => {
                result(Kind::Bytes)
            }
            (Self::Verify, Kind::Bytes, Some(Kind::Bytes), Some(Kind::Bytes)) => Kind::Bool,
            (Self::SecureBytes, ..) => return Err(format!("secureBytes expects Int, got {first}")),
            (Self::PublicKey | Self::Sign, ..) => {
                return Err(format!(
                    "{} expects a Result SigningKey EntropyError{}",
                    self.name(),
                    if matches!(self, Self::Sign) {
                        " and a Bytes message"
                    } else {
                        ""
                    },
                ));
            }
            (Self::EntropyStatus, ..) => {
                return Err("entropyStatus expects a Result (Secret Bytes) EntropyError".into());
            }
            (Self::Verify, ..) => return Err("verify expects three Bytes arguments".into()),
            (Self::GenerateSigningKey, ..) => unreachable!("checked crypto arity"),
        })
    }

    pub(super) fn apply(
        self,
        first: &Scalar,
        second: Option<&Scalar>,
        third: Option<&Scalar>,
        bindings: Option<&EffectBindings<'_>>,
    ) -> Result<Scalar, ExecutionFailure> {
        Ok(match (self, first, second, third) {
            (Self::SecureBytes, Scalar::Int(n), None, None) => {
                let outcome = bindings
                    .expect("preflighted crypto provider")
                    .secure_bytes(n.word_or_error()?)?;
                entropy_value(outcome, |value| Scalar::SecretBytes(Opaque::new(value)))
            }
            (Self::GenerateSigningKey, _, None, None) => {
                let outcome = bindings
                    .expect("preflighted crypto provider")
                    .generate_signing_key()?;
                entropy_value(outcome, |value| Scalar::SigningKey(Opaque::new(value)))
            }
            (Self::EntropyStatus, Scalar::Result(outcome), None, None) => {
                public_result(outcome, |_| Scalar::Unit)
            }
            (Self::PublicKey, Scalar::Result(outcome), None, None) => {
                public_result(outcome, |value| {
                    let Scalar::SigningKey(key) = value else {
                        unreachable!("checked signing key")
                    };
                    Scalar::Bytes(key.get().public_key().into())
                })
            }
            (Self::Sign, Scalar::Result(outcome), Some(Scalar::Bytes(message)), None) => {
                public_result(outcome, |value| {
                    let Scalar::SigningKey(key) = value else {
                        unreachable!("checked signing key")
                    };
                    Scalar::Bytes(key.get().sign(message).into())
                })
            }
            (
                Self::Verify,
                Scalar::Bytes(key),
                Some(Scalar::Bytes(message)),
                Some(Scalar::Bytes(sig)),
            ) => Scalar::Bool(crypto::verify(key, message, sig)),
            _ => unreachable!("checked crypto operands"),
        })
    }
}

fn entropy_value<T>(result: Result<T, EntropyError>, wrap: impl FnOnce(T) -> Scalar) -> Scalar {
    match result {
        Ok(value) => Scalar::ok(wrap(value)),
        Err(error) => Scalar::Result(Err(Scalar::EntropyError(error).into())),
    }
}

fn public_result(
    result: &Result<std::sync::Arc<Scalar>, std::sync::Arc<Scalar>>,
    on_success: impl FnOnce(&Scalar) -> Scalar,
) -> Scalar {
    match result {
        Ok(value) => Scalar::ok(on_success(value)),
        Err(error) => Scalar::Result(Err(error.clone())),
    }
}
