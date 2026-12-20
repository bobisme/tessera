/// The most permissive observation mode a participant permits. These grants
/// confer no application permissions (such as filesystem or provider access).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Grant {
    #[default]
    Deny,
    Metadata,
    /// May also capture source identities from an explicitly public closure.
    Source,
}

/// Classify both the content and the dependencies that control its presence.
/// A formatting operation, summary, hash or selection does not declassify.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Classification {
    Public,
    Sensitive,
    Secret,
    #[default]
    Unknown,
}

impl Classification {
    pub fn derived_with(self, other: Self) -> Self {
        self.max(other)
    }
}

/// Effective permissions established by the trusted host before observation.
/// Requesting capture cannot widen application restrictions, host policy, or
/// destination permissions. The default is off.
#[derive(Clone, Copy, Debug, Default)]
pub struct CapturePolicy(Grant);

impl CapturePolicy {
    pub fn new(application: Grant, host: Grant, requester: Grant, sink: Grant) -> Self {
        Self(application.min(host).min(requester).min(sink))
    }

    pub(super) fn check_metadata(self, classification: Classification) -> Result<(), &'static str> {
        if self.0 >= Grant::Metadata && classification == Classification::Public {
            Ok(())
        } else {
            Err("observation withheld by policy")
        }
    }

    pub(super) fn allows_source(self, classification: Classification) -> bool {
        self.0 == Grant::Source && classification == Classification::Public
    }
}
