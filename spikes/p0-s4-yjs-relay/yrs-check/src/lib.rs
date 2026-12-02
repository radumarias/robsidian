//! P0-S4 spike: decrypt the relay's stored envelopes and replay them into `yrs`,
//! to show the Rust core reaches the same text as the `yjs` editors.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use yrs::updates::decoder::Decode;
use yrs::{Doc, GetString, ReadTxn, StateVector, Transact, Update};

/// Splits the relay's `/dump` body (`[seq:u64][len:u32][envelope]...`) into envelopes.
pub fn parse_dump(mut b: &[u8]) -> Result<Vec<(u64, Vec<u8>)>, String> {
    let mut out = Vec::new();
    while !b.is_empty() {
        if b.len() < 12 {
            return Err("truncated dump header".into());
        }
        let seq = u64::from_le_bytes(b[..8].try_into().unwrap());
        let len = u32::from_le_bytes(b[8..12].try_into().unwrap()) as usize;
        let env = b.get(12..12 + len).ok_or("truncated envelope")?;
        out.push((seq, env.to_vec()));
        b = &b[12 + len..];
    }
    Ok(out)
}

/// Opens one `nonce(12) || AES-256-GCM ciphertext` envelope.
pub fn open(key: &[u8], aad: &[u8], env: &[u8]) -> Result<Vec<u8>, String> {
    if env.len() < 12 + 16 {
        return Err("envelope too short".into());
    }
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|e| e.to_string())?;
    let nonce = Nonce::try_from(&env[..12]).map_err(|_| "bad nonce")?;
    cipher
        .decrypt(&nonce, Payload { msg: &env[12..], aad })
        .map_err(|_| "authentication failed".to_string())
}

/// Result of replaying every stored envelope into a fresh `yrs` document.
pub struct Replay {
    pub text: String,
    /// The whole document as a v1 update, for the reverse check in `yjs`.
    pub full_update: Vec<u8>,
    pub plaintext_bytes: usize,
    pub updates: usize,
}

pub fn replay(key: &[u8], aad: &[u8], dump: &[u8]) -> Result<Replay, String> {
    let doc = Doc::new();
    let text = doc.get_or_insert_text("note");
    let mut plaintext_bytes = 0;
    let envs = parse_dump(dump)?;
    {
        let mut txn = doc.transact_mut();
        for (seq, env) in &envs {
            let pt = open(key, aad, env).map_err(|e| format!("seq {seq}: {e}"))?;
            plaintext_bytes += pt.len();
            let update = Update::decode_v1(&pt).map_err(|e| format!("seq {seq}: {e}"))?;
            txn.apply_update(update).map_err(|e| format!("seq {seq}: {e}"))?;
        }
        if txn.store().pending_update().is_some() {
            return Err("updates left pending: the log is missing a dependency".into());
        }
    }
    let txn = doc.transact();
    Ok(Replay {
        text: text.get_string(&txn),
        full_update: txn.encode_state_as_update_v1(&StateVector::default()),
        plaintext_bytes,
        updates: envs.len(),
    })
}

/// Wasm entry point: returns the replayed text.
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn replay_dump(key: &[u8], aad: &str, dump: &[u8]) -> Result<String, wasm_bindgen::JsValue> {
    replay(key, aad.as_bytes(), dump)
        .map(|r| r.text)
        .map_err(|e| wasm_bindgen::JsValue::from_str(&e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrong_key_fails_closed() {
        let mut dump = Vec::new();
        dump.extend_from_slice(&1u64.to_le_bytes());
        dump.extend_from_slice(&40u32.to_le_bytes());
        dump.extend_from_slice(&[0u8; 40]);
        assert!(replay(&[7u8; 32], b"x", &dump).is_err());
    }
}
