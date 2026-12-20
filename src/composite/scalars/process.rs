use super::{Kind, Scalar};
use crate::modules::{EffectBindings, IoError, ProcessOp, ProviderError};
use std::{
    ffi::OsStr,
    path::{Component, Path},
};

impl ProcessOp {
    pub(super) fn kind(self, args: [&Kind; 2]) -> Result<Kind, String> {
        use Kind::{IoError, NativeString, Path, String};
        let (inputs, output): (&[_], _) = match self {
            Self::PathFromText => (&[String], Path),
            Self::PathFromNative => (&[NativeString], Path),
            Self::Join => (&[Path, Path], Kind::result(Path, IoError)),
            Self::Display => (&[Path], String),
            Self::Decode => (&[NativeString], Kind::result(String, IoError)),
            Self::Args => (&[], Kind::result(Kind::seq(NativeString), IoError)),
            Self::EnvGet => (
                &[String],
                Kind::result(Kind::Option(NativeString.into()), IoError),
            ),
        };
        for (actual, expected) in args.into_iter().zip(inputs) {
            actual.require_public(self.name())?;
            if !expected.accepts(actual) {
                return Err(format!("{} expects {expected}, got {actual}", self.name()));
            }
        }
        Ok(output)
    }

    pub(super) fn apply(
        self,
        args: [&Scalar; 2],
        provider: Option<&mut EffectBindings<'_>>,
    ) -> Result<Scalar, ProviderError> {
        let bindings = || provider.expect("explicit provider");
        Ok(match (self, args) {
            (Self::PathFromText, [Scalar::String(text), _]) => {
                Scalar::Path(OsStr::new(text.as_ref()).into())
            }
            (Self::PathFromNative, [Scalar::NativeString(value), _]) => Scalar::Path(value.clone()),
            (Self::Join, [Scalar::Path(base), Scalar::Path(child)]) => {
                let child = Path::new(child);
                if child.has_root()
                    || matches!(child.components().next(), Some(Component::Prefix(_)))
                {
                    return Err(IoError::RootedChild.into());
                }
                Scalar::Path(Path::new(base).join(child).into_os_string().into())
            }
            (Self::Display, [Scalar::Path(path), _]) => {
                Scalar::String(path.to_string_lossy().as_ref().into())
            }
            (Self::Decode, [Scalar::NativeString(value), _]) => {
                Scalar::String(value.to_str().ok_or(IoError::InvalidText)?.into())
            }
            (Self::Args, _) => Scalar::Seq(
                bindings()
                    .args()?
                    .into_iter()
                    .map(|value| Scalar::NativeString(value.into()))
                    .collect(),
            ),
            (Self::EnvGet, [Scalar::String(name), _]) => Scalar::Option(
                bindings()
                    .env(name)?
                    .map(|value| Scalar::NativeString(value.into()).into()),
            ),
            _ => unreachable!("checked process or path argument"),
        })
    }
}
