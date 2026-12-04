//! Identifiers and scalars that cross a boundary.

use core::fmt;
use core::str::FromStr;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::ErrorCode;
use crate::env::Env;
use crate::error::{Error, Target};

fn malformed() -> Error {
    Error::Invalid {
        code: ErrorCode::IdMalformed,
        target: Target::None,
    }
}

/// Parses the canonical form only: 36 characters, lowercase, hyphenated, version 4, RFC
/// variant. Every other spelling of the same 128 bits is rejected, so the string is a
/// stable key in Yjs maps, SQLite and JS `Map`s.
fn parse_canonical_uuid(s: &str) -> Result<Uuid, Error> {
    let uuid = Uuid::try_parse(s).map_err(|_| malformed())?;
    let canonical = s.len() == 36
        && uuid.get_version_num() == 4
        && uuid.get_variant() == uuid::Variant::RFC4122
        && uuid.hyphenated().to_string() == s;
    if canonical {
        Ok(uuid)
    } else {
        Err(malformed())
    }
}

macro_rules! uuid_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        ///
        /// 128 bits in UUID version 4 layout (122 random bits), written as a lowercase
        /// hyphenated string of 36 characters. Only that canonical form parses.
        #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[cfg_attr(feature = "ts", derive(ts_rs::TS))]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(#[cfg_attr(feature = "ts", ts(type = "string"))] Uuid);

        impl $name {
            /// A new id from 16 bytes of [`Env::fill_random`].
            #[must_use]
            pub fn generate(env: &dyn Env) -> Self {
                let mut bytes = [0u8; 16];
                env.fill_random(&mut bytes);
                Self(uuid::Builder::from_random_bytes(bytes).into_uuid())
            }

            /// Parses the canonical form.
            ///
            /// # Errors
            ///
            /// [`Error::Invalid`] with [`ErrorCode::IdMalformed`] for anything else.
            pub fn parse(s: &str) -> Result<Self, Error> {
                parse_canonical_uuid(s).map(Self)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Display::fmt(&self.0.hyphenated(), f)
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($name), "({})"), self)
            }
        }

        impl FromStr for $name {
            type Err = Error;

            fn from_str(s: &str) -> Result<Self, Error> {
                Self::parse(s)
            }
        }

        impl TryFrom<String> for $name {
            type Error = Error;

            fn try_from(s: String) -> Result<Self, Error> {
                Self::parse(&s)
            }
        }

        impl From<$name> for String {
            fn from(id: $name) -> String {
                id.to_string()
            }
        }
    };
}

uuid_id! {
    /// Names a file the core tracks: a note or an attachment. Folders have no id.
    ///
    /// Assigned the first time the core sees a file, kept through edits, renames and
    /// restarts, never reused, never stored in the file and never derived from its path.
    /// It is vault-secret metadata: not safe in a log or an error report, and it never
    /// leaves the device outside the encrypted envelope.
    ///
    /// ```
    /// # use robsidian_core::api::FileId;
    /// let id = FileId::parse("0b9f6a2e-6f1c-4d0e-9a51-2c7f3e8b1d44").unwrap();
    /// assert_eq!(id.to_string(), "0b9f6a2e-6f1c-4d0e-9a51-2c7f3e8b1d44");
    /// assert!(FileId::parse("0B9F6A2E-6F1C-4D0E-9A51-2C7F3E8B1D44").is_err());
    /// ```
    FileId
}

uuid_id! {
    /// Names a vault on this device. Minted by the core when a vault is created or a folder
    /// is first opened. Local and permanent; vault-secret; never leaves the device.
    VaultId
}

uuid_id! {
    /// One Yjs history of one file. Its rules belong to P1-02a.
    LineageId
}

uuid_id! {
    /// One proposed edit of an agent tool (docs/design/agent-tools.md). Random, local to
    /// this device, never synced, never shown to the model.
    ProposalId
}

macro_rules! hex_id {
    ($(#[$doc:meta])* $name:ident, $len:literal) => {
        $(#[$doc])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[cfg_attr(feature = "ts", derive(ts_rs::TS))]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(#[cfg_attr(feature = "ts", ts(type = "string"))] [u8; $len]);

        impl $name {
            /// A new id from [`Env::fill_random`].
            #[must_use]
            pub fn generate(env: &dyn Env) -> Self {
                let mut bytes = [0u8; $len];
                env.fill_random(&mut bytes);
                Self(bytes)
            }

            /// Parses the form `Display` writes: two lowercase hex characters per byte.
            ///
            /// # Errors
            ///
            /// [`Error::Invalid`] with [`ErrorCode::IdMalformed`] for anything else.
            pub fn parse(s: &str) -> Result<Self, Error> {
                let text = s.as_bytes();
                if text.len() != $len * 2 {
                    return Err(malformed());
                }
                let mut bytes = [0u8; $len];
                for (byte, pair) in bytes.iter_mut().zip(text.chunks_exact(2)) {
                    *byte = (hex_value(pair[0])? << 4) | hex_value(pair[1])?;
                }
                Ok(Self(bytes))
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.iter().try_for_each(|b| write!(f, "{b:02x}"))
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($name), "({})"), self)
            }
        }

        impl FromStr for $name {
            type Err = Error;

            fn from_str(s: &str) -> Result<Self, Error> {
                Self::parse(s)
            }
        }

        impl TryFrom<String> for $name {
            type Error = Error;

            fn try_from(s: String) -> Result<Self, Error> {
                Self::parse(&s)
            }
        }

        impl From<$name> for String {
            fn from(id: $name) -> String {
                id.to_string()
            }
        }
    };
}

fn hex_value(c: u8) -> Result<u8, Error> {
    match c {
        b'0'..=b'9' => Ok(c - b'0'),
        b'a'..=b'f' => Ok(c - b'a' + 10),
        _ => Err(malformed()),
    }
}

hex_id! {
    /// One tab's connection to the core: 32 lowercase hex characters (16 random bytes).
    /// Made by the tab's worker when it starts. Never stored.
    ClientId, 16
}

hex_id! {
    /// One running core instance: 16 lowercase hex characters (8 random bytes). A new epoch
    /// tells clients to reopen what they had open. Never stored.
    Epoch, 8
}

macro_rules! counter_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[cfg_attr(feature = "ts", derive(ts_rs::TS))]
        #[serde(transparent)]
        pub struct $name(pub u32);
    };
}

counter_id! {
    /// One document session in one epoch. A counter from 1.
    SessionId
}

counter_id! {
    /// One subscription in one epoch. A counter from 1.
    SubscriptionId
}

counter_id! {
    /// One chunked upload (`WriteFileBegin` to `WriteFileCommit` or `WriteFileAbort`) in one
    /// epoch. A counter from 1.
    UploadId
}

counter_id! {
    /// Chosen by the client, unique per [`ClientId`]. The core keys requests by
    /// `(ClientId, RequestId)`.
    RequestId
}

/// Wall-clock time: integer milliseconds since the Unix epoch. A `number` in TypeScript
/// (within ±2^53).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(transparent)]
pub struct Timestamp(#[cfg_attr(feature = "ts", ts(type = "number"))] i64);

impl Timestamp {
    /// From milliseconds since the Unix epoch.
    #[must_use]
    pub const fn from_millis(ms: i64) -> Self {
        Self(ms)
    }

    /// Milliseconds since the Unix epoch.
    #[must_use]
    pub const fn as_millis(self) -> i64 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::env::ManualEnv;

    #[test]
    fn generated_file_ids_are_canonical_v4() {
        let env = ManualEnv::new(42);
        let id = FileId::generate(&env);
        let text = id.to_string();
        assert_eq!(text.len(), 36);
        assert_eq!(text.as_bytes()[14], b'4');
        assert_eq!(FileId::parse(&text).unwrap(), id);
        assert_ne!(FileId::generate(&env), id);
    }

    #[test]
    fn only_the_canonical_form_parses() {
        let good = "0b9f6a2e-6f1c-4d0e-9a51-2c7f3e8b1d44";
        assert!(FileId::parse(good).is_ok());
        for bad in [
            "0b9f6a2e6f1c4d0e9a512c7f3e8b1d44",
            "{0b9f6a2e-6f1c-4d0e-9a51-2c7f3e8b1d44}",
            "urn:uuid:0b9f6a2e-6f1c-4d0e-9a51-2c7f3e8b1d44",
            "0b9f6a2e-6f1c-1d0e-9a51-2c7f3e8b1d44", // version 1
            "0b9f6a2e-6f1c-4d0e-1a51-2c7f3e8b1d44", // NCS variant
            "",
        ] {
            let err = FileId::parse(bad).unwrap_err();
            assert_eq!(err.code(), ErrorCode::IdMalformed, "{bad}");
        }
    }

    #[test]
    fn ids_serialize_as_strings() {
        let id = VaultId::parse("0b9f6a2e-6f1c-4d0e-9a51-2c7f3e8b1d44").unwrap();
        let json = serde_json::to_string(&id).unwrap();
        assert_eq!(json, "\"0b9f6a2e-6f1c-4d0e-9a51-2c7f3e8b1d44\"");
        assert_eq!(serde_json::from_str::<VaultId>(&json).unwrap(), id);
        assert!(serde_json::from_str::<VaultId>("\"nope\"").is_err());
    }

    #[test]
    fn hex_ids_round_trip() {
        let env = ManualEnv::new(7);
        let epoch = Epoch::generate(&env);
        assert_eq!(epoch.to_string().len(), 16);
        assert_eq!(Epoch::parse(&epoch.to_string()).unwrap(), epoch);
        let client = ClientId::generate(&env);
        assert_eq!(client.to_string().len(), 32);
        assert_eq!(ClientId::parse(&client.to_string()).unwrap(), client);
        assert!(Epoch::parse("ABCDEF0123456789").is_err());
        assert!(Epoch::parse("abcdef012345678").is_err());
    }

    #[test]
    fn scalars_are_numbers() {
        assert_eq!(serde_json::to_string(&SessionId(3)).unwrap(), "3");
        assert_eq!(
            serde_json::to_string(&Timestamp::from_millis(1_700_000_000_000)).unwrap(),
            "1700000000000"
        );
    }
}
