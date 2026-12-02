//! The content-addressed genesis (the note's "Genesis"): a note's history starts with one
//! insert of its first text by a client derived from that text, so two devices that create
//! a note from the same text create the same first update.

use sha2::{Digest, Sha256};
use yrs::{ClientID, Doc, ReadTxn, Text, Transact};

use super::client::{EMPTY_UPDATE, full_state, new_doc, text_of};
use super::{TEXT_ROOT, utf16_len};

/// The domain of the genesis hash. Any change to the genesis rule bumps it.
pub(crate) const GENESIS_DOMAIN: &[u8] = b"robsidian/genesis/v1\0";

/// The genesis client of `text`: the first 8 bytes of SHA-256 over the domain and the
/// UTF-8 text, big-endian, shifted right by 11 to 53 bits. `None` for the empty text.
pub(crate) fn genesis_id(text: &str) -> Option<u64> {
    if text.is_empty() {
        return None;
    }
    let mut hasher = Sha256::new();
    hasher.update(GENESIS_DOMAIN);
    hasher.update(text.as_bytes());
    let digest = hasher.finalize();
    let mut first = [0u8; 8];
    first.copy_from_slice(&digest[..8]);
    Some(u64::from_be_bytes(first) >> 11)
}

/// The genesis update of `text`: one insert at 0 by the genesis client in a scratch
/// document. The empty text has no genesis; its document starts empty.
pub(crate) fn genesis_update(text: &str) -> Vec<u8> {
    let Some(id) = genesis_id(text) else {
        return EMPTY_UPDATE.to_vec();
    };
    let doc = new_doc("genesis", ClientID::new(id));
    let root = doc.get_or_insert_text(TEXT_ROOT);
    {
        let mut txn = doc.transact_mut();
        root.insert(&mut txn, 0, text);
    }
    full_state(&doc)
}

/// Whether the document holds only its genesis: its state vector names only the genesis
/// client of its text with the text's whole length, or it is empty. A deletion changes the
/// length and any insert adds a client, so no delete set is needed.
pub(crate) fn at_genesis(doc: &Doc) -> bool {
    let sv = doc.transact().state_vector();
    let text = text_of(doc);
    let mut clients = sv.iter();
    match (clients.next(), clients.next()) {
        (None, _) => text.is_empty(),
        (Some((client, clock)), None) => {
            genesis_id(&text) == Some(client.get()) && *clock == utf16_len(&text)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::env::ManualEnv;
    use crate::model::client::{apply, fresh_client, load};
    use yrs::StateVector;

    /// The golden vector (document-model.md, "Genesis"), shared with the `yjs` test.
    const FIXTURE: &str = include_str!("../../tests/fixtures/genesis-v1.json");

    fn fixture_field(name: &str) -> String {
        let key = format!("\"{name}\": ");
        let start = FIXTURE.find(&key).unwrap() + key.len();
        let rest = &FIXTURE[start..];
        let end = rest.find([',', '\n', '}']).unwrap();
        rest[..end].trim().trim_matches('"').to_owned()
    }

    #[test]
    fn golden_update_plan() {
        let text = fixture_field("text").replace("\\n", "\n");
        assert_eq!(text, "# Plan\n- one\n");
        let id: u64 = fixture_field("genesisId").parse().unwrap();
        assert_eq!(genesis_id(&text), Some(id));
        assert_eq!(id, 1_921_648_015_257_371);
        let hex: String = genesis_update(&text)
            .iter()
            .fold(String::new(), |mut s, b| {
                use core::fmt::Write as _;
                let _ = write!(s, "{b:02x}");
                s
            });
        assert_eq!(hex, fixture_field("update"));
        assert_eq!(hex.len(), 74);
    }

    #[test]
    fn same_text_same_update() {
        let a = genesis_update("Hello world\n");
        let b = genesis_update("Hello world\n");
        assert_eq!(a, b);
        let env = ManualEnv::new(2);
        let one = load(&env, "x", [a.as_slice()]).unwrap();
        apply(&one, &b, "sync").unwrap();
        assert_eq!(text_of(&one), "Hello world\n");
        assert!(at_genesis(&one));
        assert_eq!(genesis_id(""), None);
        assert_eq!(genesis_update(""), EMPTY_UPDATE);
    }

    #[test]
    fn leaving_the_genesis() {
        let env = ManualEnv::new(3);
        let doc = load(&env, "x", [genesis_update("Draft\n").as_slice()]).unwrap();
        assert!(at_genesis(&doc));
        let root = doc.get_or_insert_text(TEXT_ROOT);
        root.remove_range(&mut doc.transact_mut(), 0, 1);
        assert!(!at_genesis(&doc), "a deletion alone leaves the genesis");
        let empty = load(&env, "y", []).unwrap();
        assert!(at_genesis(&empty));
        let root = empty.get_or_insert_text(TEXT_ROOT);
        root.insert(&mut empty.transact_mut(), 0, "x");
        assert!(!at_genesis(&empty));
        let _ = fresh_client(&env, &StateVector::default());
    }
}
