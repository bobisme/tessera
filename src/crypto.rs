//! Opaque OS-backed secrets and high-level Ed25519 provider bindings.
use ed25519_dalek::{Signature, Signer, SigningKey as DalekKey, VerifyingKey};
use std::fmt;
use zeroize::Zeroizing;

/// Upper bound for one `secureBytes` request, including through the Rust API.
pub const MAX_SECURE_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum EntropyError {
    Denied,
    InvalidLength,
    Unavailable,
}

/// Opaque storage that wipes its buffer on drop.
pub struct SecretBytes {
    _bytes: Zeroizing<Vec<u8>>,
}

/// OS-generated Ed25519 signing key. The provider wipes it on final drop.
pub struct SigningKey(DalekKey);

macro_rules! redacted_debug {
    ($kind:ident) => {
        impl fmt::Debug for $kind {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(concat!("<opaque ", stringify!($kind), ">"))
            }
        }
    };
}

redacted_debug!(SecretBytes);
redacted_debug!(SigningKey);

/// The source is fixed to the platform CSPRNG. No seed or fallback is accepted.
pub struct OsEntropyProvider;

impl OsEntropyProvider {
    pub(crate) fn secure_bytes(&self, count: i64) -> Result<SecretBytes, EntropyError> {
        let count = usize::try_from(count)
            .ok()
            .filter(|&count| count <= MAX_SECURE_BYTES)
            .ok_or(EntropyError::InvalidLength)?;
        let mut bytes = Zeroizing::new(Vec::new());
        bytes
            .try_reserve_exact(count)
            .map_err(|_| EntropyError::Unavailable)?;
        bytes.resize(count, 0);
        fill_secret_bytes(bytes, getrandom::fill)
    }

    pub(crate) fn generate_signing_key(&self) -> Result<SigningKey, EntropyError> {
        let mut seed = Zeroizing::new([0; 32]);
        fill(seed.as_mut(), getrandom::fill)?;
        Ok(SigningKey(DalekKey::from_bytes(&seed)))
    }
}

fn fill_secret_bytes(
    mut bytes: Zeroizing<Vec<u8>>,
    os_fill: impl FnOnce(&mut [u8]) -> Result<(), getrandom::Error>,
) -> Result<SecretBytes, EntropyError> {
    fill(&mut bytes, os_fill)?;
    Ok(SecretBytes { _bytes: bytes })
}

fn fill(
    bytes: &mut [u8],
    os_fill: impl FnOnce(&mut [u8]) -> Result<(), getrandom::Error>,
) -> Result<(), EntropyError> {
    os_fill(bytes).map_err(|_| EntropyError::Unavailable)
}

impl SigningKey {
    pub fn public_key(&self) -> [u8; 32] {
        public_key(&self.0)
    }

    pub fn sign(&self, message: &[u8]) -> [u8; 64] {
        sign(&self.0, message)
    }
}

fn public_key(key: &DalekKey) -> [u8; 32] {
    key.verifying_key().to_bytes()
}

fn sign(key: &DalekKey, message: &[u8]) -> [u8; 64] {
    key.sign(message).to_bytes()
}

/// Verify a detached Ed25519 signature with the provider's strict verifier.
pub fn verify(public_key: &[u8], message: &[u8], signature: &[u8]) -> bool {
    let (Ok(public_key), Ok(signature)) = (public_key.try_into(), signature.try_into()) else {
        return false;
    };
    VerifyingKey::from_bytes(public_key).is_ok_and(|key| {
        key.verify_strict(message, &Signature::from_bytes(signature))
            .is_ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex<const N: usize>(input: &str) -> [u8; N] {
        let input = input.split_whitespace().collect::<String>();
        assert_eq!(input.len(), 2 * N);
        std::array::from_fn(|i| u8::from_str_radix(&input[2 * i..2 * i + 2], 16).unwrap())
    }

    #[test]
    fn rfc8032_section_7_1_test_2() {
        // The raw provider key stays in this test; it cannot become a production handle.
        let key = DalekKey::from_bytes(&hex(
            "4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb",
        ));
        let expected_key =
            hex::<32>("3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c");
        let expected_signature = hex::<64>(
            "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da
             085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00",
        );
        assert_eq!(public_key(&key), expected_key);
        assert_eq!(sign(&key, &[0x72]), expected_signature);
        assert!(verify(&expected_key, &[0x72], &expected_signature));
        assert!(!verify(&expected_key, &[0x73], &expected_signature));
        assert!(!verify(&expected_key, &[0x72], &expected_signature[..63]));
    }

    #[test]
    fn failed_fill_cannot_produce_a_handle() {
        let mut calls = 0;
        let result = fill_secret_bytes(Zeroizing::new(vec![0; 32]), |output| {
            calls += 1;
            output[0] = 7;
            Err(getrandom::Error::UNSUPPORTED)
        });
        assert_eq!(result.unwrap_err(), EntropyError::Unavailable);
        assert_eq!(calls, 1);
    }
}
