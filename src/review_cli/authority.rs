//! Publication authority comes from a protected Git ref, outside patch input.
use super::review_git::Git;
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    schema: String,
    reference: String,
    package: String,
    specification: String,
    owner: String,
    author: String,
    approver: String,
}

#[derive(Serialize)]
pub(super) struct Authority {
    pub policy_ref: String,
    pub commit: String,
    #[serde(flatten)]
    policy: Policy,
}

fn key(hex: &str) -> Result<[u8; 32], String> {
    blake3::Hash::from_hex(hex)
        .map(|bytes| *bytes.as_bytes())
        .map_err(|_| "review policy keys must contain 64 hex digits".into())
}

impl Authority {
    pub fn load(git: &Git, reference: &str, package: &Path) -> Result<Option<Self>, String> {
        let suffix = reference
            .strip_prefix("refs/tessera/review/")
            .ok_or("expected a publication ref")?;
        let policy_ref = format!("refs/tessera/policy/{suffix}");
        let Some(commit) = git.policy_tip(&policy_ref)? else {
            return Ok(None);
        };
        let bytes = git.policy_blob(&commit, "policy.json")?;
        let signature = git.policy_blob(&commit, "policy.sig")?;
        let policy: Policy =
            serde_json::from_slice(&bytes).map_err(|error| format!("review policy: {error}"))?;
        let package_name = if package.as_os_str().is_empty() {
            Path::new(".")
        } else {
            package
        };
        if policy.schema != "tessera.review-policy.v1"
            || policy.reference != reference
            || Path::new(&policy.package) != package_name
        {
            return Err("review policy has the wrong schema, publication ref or package".into());
        }
        let owner = key(&policy.owner)?;
        let author = key(&policy.author)?;
        let approver = key(&policy.approver)?;
        if author == approver || owner == author || owner == approver {
            return Err("review policy requires distinct owner, author and approver keys".into());
        }
        if !tessera::crypto::verify(&owner, &bytes, &signature) {
            return Err("invalid specification owner signature on review policy".into());
        }
        git.require_commit(&policy.specification)?;
        Ok(Some(Self {
            policy_ref,
            commit,
            policy,
        }))
    }

    pub fn specification(&self) -> &str {
        &self.policy.specification
    }

    pub fn attest(&self, message: &str, path: &str, approval: bool) -> Result<(), String> {
        let (role, public_key) = if approval {
            ("approval", &self.policy.approver)
        } else {
            ("author", &self.policy.author)
        };
        let signature = fs::read(path).map_err(|error| format!("{path}: {error}"))?;
        if !tessera::crypto::verify(&key(public_key)?, message.as_bytes(), &signature) {
            return Err(format!("invalid or stale {role} attestation"));
        }
        Ok(())
    }
}
