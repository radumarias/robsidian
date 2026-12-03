//! Client ids and building documents (the note's "Client ids" and "Shape and options").
//!
//! Every document gets a fresh client id each time it is loaded, drawn from [`Env`] after
//! the stored updates were read, so it never repeats a client the document holds. Client
//! ids are never stored. The core never calls `Doc::new`, `Options::default`,
//! `Options::with_client_id` or `ClientID::random`, the `yrs` paths that draw from
//! `fastrand`.

use yrs::updates::decoder::Decode;
use yrs::{ClientID, Doc, GetString, OffsetKind, Options, ReadTxn, StateVector, Transact, Update};

use super::TEXT_ROOT;
use crate::api::ErrorCode;
use crate::env::Env;
use crate::error::{Error, Target};

/// The empty document's update: no structs, an empty delete set.
pub(crate) const EMPTY_UPDATE: [u8; 2] = [0, 0];

pub(crate) fn corrupt(source: impl Into<crate::error::BoxError>) -> Error {
    Error::Corrupt {
        code: ErrorCode::YjsUpdate,
        target: Target::None,
        source: Some(source.into()),
    }
}

/// A random 53-bit client id that `avoid` does not hold and that is not 0.
pub(crate) fn fresh_client(env: &dyn Env, avoid: &StateVector) -> ClientID {
    loop {
        let mut bytes = [0u8; 8];
        env.fill_random(&mut bytes);
        let value = u64::from_le_bytes(bytes) >> 11;
        let id = ClientID::new(value);
        if value != 0 && !avoid.contains_client(&id) {
            return id;
        }
    }
}

/// A document with the note's options: UTF-16 offsets, garbage collection on.
pub(crate) fn new_doc(guid: &str, client: ClientID) -> Doc {
    let mut options = Options::with_guid_and_client_id(guid.into(), client);
    options.offset_kind = OffsetKind::Utf16;
    options.skip_gc = false;
    Doc::with_options(options)
}

/// Merges stored updates into one.
pub(crate) fn merge<'a>(updates: impl IntoIterator<Item = &'a [u8]>) -> Result<Vec<u8>, Error> {
    let updates: Vec<&[u8]> = updates.into_iter().collect();
    match updates.as_slice() {
        [] => Ok(EMPTY_UPDATE.to_vec()),
        [one] => Ok(one.to_vec()),
        _ => yrs::merge_updates_v1(updates).map_err(corrupt),
    }
}

/// The state vector of an update, read without building a document.
pub(crate) fn state_vector_of(update: &[u8]) -> Result<StateVector, Error> {
    let sv = yrs::encode_state_vector_from_update_v1(update).map_err(corrupt)?;
    StateVector::decode_v1(&sv).map_err(corrupt)
}

/// Builds a document from stored updates, with a fresh client id that none of them holds.
pub(crate) fn load<'a>(
    env: &dyn Env,
    guid: &str,
    updates: impl IntoIterator<Item = &'a [u8]>,
) -> Result<Doc, Error> {
    let merged = merge(updates)?;
    let sv = state_vector_of(&merged)?;
    let doc = new_doc(guid, fresh_client(env, &sv));
    apply(&doc, &merged, "load")?;
    Ok(doc)
}

/// Applies one update v1 in its own transaction.
pub(crate) fn apply(doc: &Doc, update: &[u8], origin: &str) -> Result<(), Error> {
    let update = Update::decode_v1(update).map_err(corrupt)?;
    let mut txn = doc.transact_mut_with(origin);
    txn.apply_update(update).map_err(corrupt)
}

/// The whole state of a document, pending structs included.
pub(crate) fn full_state(doc: &Doc) -> Vec<u8> {
    doc.transact()
        .encode_state_as_update_v1(&StateVector::default())
}

/// A note document's text.
pub(crate) fn text_of(doc: &Doc) -> String {
    let text = doc.get_or_insert_text(TEXT_ROOT);
    let txn = doc.transact();
    text.get_string(&txn)
}

/// A `gone` read as a state vector, or `None` when it is not one: a whole number of
/// `(client, clock)` pairs with every client id below 2^53. `StateVector::decode_v1`
/// asserts the second in debug builds, and a `gone` can be a hash (an entry with no
/// document on the deleting device).
pub(crate) fn sv_of(bytes: &[u8]) -> Option<StateVector> {
    use yrs::encoding::read::{Cursor, Read};
    let mut cursor = Cursor::new(bytes);
    let len: u64 = cursor.read_var().ok()?;
    for _ in 0..len {
        let client: u64 = cursor.read_var().ok()?;
        let _clock: u64 = cursor.read_var().ok()?;
        if client >= 1 << 53 {
            return None;
        }
    }
    if cursor.has_content() {
        return None;
    }
    StateVector::decode_v1(bytes).ok()
}

/// Whether `a` holds everything `b` holds apart from the clock ranges in `except`
/// (`(client, from, to)`, `to` exclusive): what a deleted note's `gone` must cover of its
/// state vector, the ranges a link rewrite listed in `rw` aside (E7a).
pub(crate) fn covers_except(a: &StateVector, b: &StateVector, except: &[(u64, u64, u64)]) -> bool {
    b.iter().all(|(client, clock)| {
        let mut at = u64::from(a.get(client));
        let clock = u64::from(*clock);
        // Ranges can chain: walk forward while one starts at or before where we are.
        loop {
            if at >= clock {
                return true;
            }
            let next = except
                .iter()
                .filter(|(c, from, to)| *c == client.get() && *from <= at && *to > at)
                .map(|(_, _, to)| *to)
                .max();
            match next {
                Some(to) => at = to,
                None => return false,
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::env::ManualEnv;

    #[test]
    fn fresh_clients_avoid_the_state_vector_and_stay_in_53_bits() {
        let env = ManualEnv::new(9);
        let first = fresh_client(&env, &StateVector::default());
        assert!(first.get() < 1 << 53);
        let mut avoid = StateVector::default();
        avoid.set_max(first, 1);
        let env = ManualEnv::new(9);
        assert_ne!(fresh_client(&env, &avoid), first);
    }

    #[test]
    fn load_merges_and_reads_the_text() {
        let env = ManualEnv::new(1);
        let doc = new_doc("g", fresh_client(&env, &StateVector::default()));
        {
            let text = doc.get_or_insert_text(TEXT_ROOT);
            let mut txn = doc.transact_mut();
            yrs::Text::insert(&text, &mut txn, 0, "hi\n");
        }
        let state = full_state(&doc);
        let again = load(&env, "g", [state.as_slice(), EMPTY_UPDATE.as_slice()]).unwrap();
        assert_eq!(text_of(&again), "hi\n");
        assert_ne!(again.client_id(), doc.client_id());
        assert_eq!(text_of(&load(&env, "g", []).unwrap()), "");
    }

    /// `sv_of` reads a real state vector, and turns down a hash, a client id of 2^53 and
    /// trailing bytes, without the debug panic `StateVector::decode_v1` has for the second.
    #[test]
    fn sv_of_reads_only_a_state_vector() {
        use yrs::encoding::write::Write;
        use yrs::updates::encoder::Encode;
        let env = ManualEnv::new(2);
        let doc = new_doc("g", fresh_client(&env, &StateVector::default()));
        {
            let text = doc.get_or_insert_text(TEXT_ROOT);
            let mut txn = doc.transact_mut();
            yrs::Text::insert(&text, &mut txn, 0, "hi\n");
        }
        let sv = doc.transact().state_vector();
        assert_eq!(sv_of(&sv.encode_v1()), Some(sv.clone()));
        assert_eq!(sv_of(&super::super::Hash::of(b"x").0), None);
        let mut big = Vec::new();
        big.write_var(1u64);
        big.write_var(1u64 << 53);
        big.write_var(1u64);
        assert_eq!(sv_of(&big), None);
        let mut trailing = sv.encode_v1();
        trailing.push(0);
        assert_eq!(sv_of(&trailing), None);
    }
}
