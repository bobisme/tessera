//! The contents of a `String`. Like a list, it grows in the storage of the
//! version that it extends (`items.rs`), so a loop that adds to a text does not
//! copy it each time, and every older version stays as it is.
use super::items::{Items, LONG};
use crate::shared::Arc;
use std::{borrow::Cow, ops::Deref};

/// UTF-8 bytes. Only complete texts become one, and an append adds another
/// complete text.
#[derive(Clone, PartialEq)]
pub(crate) struct Text(Items<u8>);

impl Text {
    /// Whether an append continues in this storage, or in that of the result.
    /// Making a new text costs less for a short one.
    pub(super) fn is_long(&self) -> bool {
        self.0.len() >= LONG
    }

    pub(super) fn followed_by(&self, more: &str) -> Self {
        Self(self.0.followed_by(more.as_bytes()))
    }

    /// The same bytes, without a copy.
    pub(super) fn bytes(&self) -> Items<u8> {
        self.0.clone()
    }

    /// As the key of a table. Only a text that is no `Arc` yet is copied.
    pub(super) fn shared(&self) -> Arc<str> {
        let bytes = Arc::into_raw(self.0.shared());
        // SAFETY: both types have the same layout, and these bytes are UTF-8.
        unsafe { Arc::from_raw(bytes as *const str) }
    }
}

impl Deref for Text {
    type Target = str;

    #[inline]
    fn deref(&self) -> &str {
        // SAFETY: see the type.
        unsafe { std::str::from_utf8_unchecked(&self.0) }
    }
}

impl AsRef<str> for Text {
    fn as_ref(&self) -> &str {
        self
    }
}

impl std::fmt::Debug for Text {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        (**self).fmt(f)
    }
}

impl std::fmt::Display for Text {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        (**self).fmt(f)
    }
}

impl From<&str> for Text {
    fn from(text: &str) -> Self {
        Self(text.as_bytes().into())
    }
}

impl From<String> for Text {
    fn from(text: String) -> Self {
        Self(Items::Exact(text.into_bytes().into()))
    }
}

impl From<Cow<'_, str>> for Text {
    fn from(text: Cow<'_, str>) -> Self {
        match text {
            Cow::Borrowed(text) => text.into(),
            Cow::Owned(text) => text.into(),
        }
    }
}

impl From<Arc<str>> for Text {
    fn from(text: Arc<str>) -> Self {
        Self(Items::Exact(text.into()))
    }
}

#[cfg(test)]
mod tests;
