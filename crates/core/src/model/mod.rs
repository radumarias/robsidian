//! The document model's pure layer (docs/design/document-model.md): genesis, the diff and
//! the merge by hunks, the text envelope, the vault document's registers and the view
//! with its repairs. Nothing here does I/O; randomness comes only from [`Env`].
//!
//! [`crate::vault`] holds the state, the storage calls, the op log and the flows.
//!
//! [`Env`]: crate::env::Env

pub(crate) mod client;
pub(crate) mod date;
pub(crate) mod envelope;
pub(crate) mod genesis;
pub(crate) mod incview;
pub(crate) mod join;
pub(crate) mod proposal;
pub(crate) mod text;
pub(crate) mod vaultdoc;
pub(crate) mod view;

use core::fmt;

use sha2::{Digest, Sha256};

use crate::env::Env;

/// The root of a note document: one `Y.Text` holding the canonical Markdown.
pub(crate) const TEXT_ROOT: &str = "markdown";

/// Length in UTF-16 code units, the unit of `yrs` positions with `OffsetKind::Utf16`.
pub(crate) fn utf16_len(s: &str) -> u32 {
    u32::try_from(s.encode_utf16().count()).unwrap_or(u32::MAX)
}

/// A folder's id. Internal: it never crosses a boundary. The same layout as `FileId`
/// (UUID v4, canonical lowercase hyphenated string), so ids order as their strings do.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct FolderId(uuid::Uuid);

impl FolderId {
    pub(crate) fn generate(env: &dyn Env) -> Self {
        let mut bytes = [0u8; 16];
        env.fill_random(&mut bytes);
        Self(uuid::Builder::from_random_bytes(bytes).into_uuid())
    }

    /// The canonical form only.
    pub(crate) fn parse(s: &str) -> Option<Self> {
        let id = uuid::Uuid::try_parse(s).ok()?;
        (id.hyphenated().to_string() == s).then_some(Self(id))
    }
}

impl fmt::Display for FolderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0.hyphenated(), f)
    }
}

impl fmt::Debug for FolderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "d:{}", &self.to_string()[..8])
    }
}

/// SHA-256 of a file's bytes (decision 4 of the note's changes to storage.md).
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct Hash(pub(crate) [u8; 32]);

impl Hash {
    pub(crate) fn of(bytes: &[u8]) -> Self {
        Self(Sha256::digest(bytes).into())
    }

    pub(crate) fn from_slice(bytes: &[u8]) -> Option<Self> {
        <[u8; 32]>::try_from(bytes).ok().map(Self)
    }
}

impl fmt::Debug for Hash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for b in &self.0[..6] {
            write!(f, "{b:02x}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::env::ManualEnv;

    #[test]
    fn folder_ids_round_trip_and_order_as_strings() {
        let env = ManualEnv::new(4);
        let a = FolderId::generate(&env);
        let b = FolderId::generate(&env);
        assert_eq!(FolderId::parse(&a.to_string()), Some(a));
        assert_eq!(a.cmp(&b), a.to_string().cmp(&b.to_string()));
        assert_eq!(FolderId::parse(&a.to_string().to_uppercase()), None);
    }

    #[test]
    fn hash_and_utf16() {
        assert_eq!(Hash::of(b"").0[0], 0xe3);
        assert_eq!(utf16_len("a🍪"), 3);
    }
}
