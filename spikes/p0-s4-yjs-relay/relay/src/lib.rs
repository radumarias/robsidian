//! P0-S4 spike: a ciphertext-only Yjs relay as a workers-rs Durable Object.
//!
//! The object never parses or decrypts a Yjs update. It stores each client
//! envelope (`nonce || AES-GCM ciphertext`) as an opaque blob with a server
//! sequence number, and relays it to the other sockets of the room.
//!
//! Wire format (binary WebSocket frames, little-endian integers):
//!
//! client -> relay
//!   0x01 HELLO  since:u64                 replay every update with seq > since
//!   0x02 PUSH   msg_id:u32 envelope       store and fan out one envelope
//! relay -> client
//!   0x10 UPDATE seq:u64 envelope          replayed or live update
//!   0x11 ACK    msg_id:u32 seq:u64        the sender's PUSH was stored as seq
//!   0x12 SYNCED head:u64                  the replay that followed HELLO is complete
//!
//! Sockets are accepted with the hibernation API (`accept_web_socket`), and the
//! only per-socket state is a serialized attachment, so the object can be
//! evicted between messages without losing anything.

use serde::{Deserialize, Serialize};
use worker::{
    DurableObject, Env, Request, Response, Result, SqlStorageValue, State, WebSocket,
    WebSocketIncomingMessage, WebSocketPair, durable_object, event,
};

const HELLO: u8 = 0x01;
const PUSH: u8 = 0x02;
const UPDATE: u8 = 0x10;
const ACK: u8 = 0x11;
const SYNCED: u8 = 0x12;

/// Upper bound on one envelope, well under the 1 MiB WebSocket message limit.
const MAX_ENVELOPE: usize = 512 * 1024;

#[event(fetch)]
async fn fetch(req: Request, env: Env, _ctx: worker::Context) -> Result<Response> {
    // Routes: /room/<name> (WebSocket) and /room/<name>/dump (test-only read of stored blobs).
    let path = req.path();
    let mut parts = path.trim_start_matches('/').split('/');
    match (parts.next(), parts.next()) {
        (Some("room"), Some(name)) if !name.is_empty() => {
            let stub = env.durable_object("RELAY")?.get_by_name(name)?;
            stub.fetch_with_request(req).await
        }
        _ => Response::error("not found", 404),
    }
}

#[derive(Serialize, Deserialize)]
struct Attachment {
    conn: u32,
    ready: bool,
}

#[durable_object]
pub struct Relay {
    state: State,
    /// Random per constructed instance; a change while sockets stay open shows the
    /// object was evicted (hibernated) and rebuilt. Test-only, exposed on `/dump`.
    instance: u32,
}

impl Relay {
    fn ensure_schema(&self) -> Result<()> {
        self.state.storage().sql().exec(
            "CREATE TABLE IF NOT EXISTS updates (\
               seq INTEGER PRIMARY KEY AUTOINCREMENT,\
               env BLOB NOT NULL)",
            None,
        )?;
        Ok(())
    }

    fn head(&self) -> Result<u64> {
        let rows: Vec<Vec<SqlStorageValue>> = self
            .state
            .storage()
            .sql()
            .exec("SELECT COALESCE(MAX(seq), 0) FROM updates", None)?
            .raw()
            .collect::<Result<_>>()?;
        Ok(match rows.first().and_then(|r| r.first()) {
            Some(SqlStorageValue::Integer(n)) => u64::try_from(*n).unwrap_or(0),
            Some(SqlStorageValue::Float(f)) => *f as u64,
            _ => 0,
        })
    }

    fn dump(&self) -> Result<Vec<u8>> {
        // [seq:u64][len:u32][envelope]...  (spike-only endpoint used by the tests)
        let mut out = Vec::new();
        for row in self
            .state
            .storage()
            .sql()
            .exec("SELECT seq, env FROM updates ORDER BY seq", None)?
            .raw()
        {
            let row = row?;
            if let [SqlStorageValue::Integer(seq), SqlStorageValue::Blob(env)] = row.as_slice() {
                out.extend_from_slice(&(*seq as u64).to_le_bytes());
                out.extend_from_slice(&(env.len() as u32).to_le_bytes());
                out.extend_from_slice(env);
            }
        }
        Ok(out)
    }

    fn on_hello(&self, ws: &WebSocket, since: u64) -> Result<()> {
        let since = i64::try_from(since).unwrap_or(i64::MAX);
        let mut head = since.max(0) as u64;
        for row in self
            .state
            .storage()
            .sql()
            .exec(
                "SELECT seq, env FROM updates WHERE seq > ? ORDER BY seq",
                vec![SqlStorageValue::Integer(since)],
            )?
            .raw()
        {
            let row = row?;
            if let [SqlStorageValue::Integer(seq), SqlStorageValue::Blob(env)] = row.as_slice() {
                let seq = *seq as u64;
                head = head.max(seq);
                ws.send_with_bytes(frame(UPDATE, &seq.to_le_bytes(), env))?;
            }
        }
        let head = head.max(self.head()?);
        ws.send_with_bytes(frame(SYNCED, &head.to_le_bytes(), &[]))?;
        if let Some(mut a) = ws.deserialize_attachment::<Attachment>()? {
            a.ready = true;
            ws.serialize_attachment(&a)?;
        }
        Ok(())
    }

    fn on_push(&self, ws: &WebSocket, msg_id: u32, envelope: &[u8]) -> Result<()> {
        if envelope.is_empty() || envelope.len() > MAX_ENVELOPE {
            ws.close(Some(1009), Some("bad envelope size"))?;
            return Ok(());
        }
        let rows: Vec<Vec<SqlStorageValue>> = self
            .state
            .storage()
            .sql()
            .exec(
                "INSERT INTO updates (env) VALUES (?) RETURNING seq",
                vec![SqlStorageValue::Blob(envelope.to_vec())],
            )?
            .raw()
            .collect::<Result<_>>()?;
        let seq = match rows.first().and_then(|r| r.first()) {
            Some(SqlStorageValue::Integer(n)) => *n as u64,
            Some(SqlStorageValue::Float(f)) => *f as u64,
            _ => return Err("insert returned no seq".into()),
        };
        let me = ws.deserialize_attachment::<Attachment>()?.map(|a| a.conn);
        ws.send_with_bytes(frame(ACK, &msg_id.to_le_bytes(), &seq.to_le_bytes()))?;
        let out = frame(UPDATE, &seq.to_le_bytes(), envelope);
        for peer in self.state.get_websockets() {
            match peer.deserialize_attachment::<Attachment>() {
                Ok(Some(a)) if a.ready && Some(a.conn) != me => {
                    // A peer that went away is cleaned up by its close event.
                    let _ = peer.send_with_bytes(&out);
                }
                _ => {}
            }
        }
        Ok(())
    }
}

fn frame(kind: u8, a: &[u8], b: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(1 + a.len() + b.len());
    v.push(kind);
    v.extend_from_slice(a);
    v.extend_from_slice(b);
    v
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

impl DurableObject for Relay {
    fn new(state: State, _env: Env) -> Self {
        Self { state, instance: (js_sys_random() * f64::from(u32::MAX)) as u32 }
    }

    async fn fetch(&self, req: Request) -> Result<Response> {
        self.ensure_schema()?;
        if req.path().ends_with("/dump") {
            let mut resp = Response::from_bytes(self.dump()?)?;
            let h = resp.headers_mut();
            h.set("x-db-size", &self.state.storage().sql().database_size().to_string())?;
            h.set("x-instance", &self.instance.to_string())?;
            h.set("x-sockets", &self.state.get_websockets().len().to_string())?;
            return Ok(resp);
        }
        if req.headers().get("Upgrade")?.as_deref() != Some("websocket") {
            return Response::error("expected websocket", 426);
        }
        let pair = WebSocketPair::new()?;
        // Hibernation API: the runtime owns the socket and wakes the object per message.
        self.state.accept_web_socket(&pair.server);
        let conn = (js_sys_random() * f64::from(u32::MAX)) as u32;
        pair.server
            .serialize_attachment(&Attachment { conn, ready: false })?;
        Response::from_websocket(pair.client)
    }

    async fn websocket_message(
        &self,
        ws: WebSocket,
        message: WebSocketIncomingMessage,
    ) -> Result<()> {
        self.ensure_schema()?;
        let WebSocketIncomingMessage::Binary(b) = message else {
            ws.close(Some(1003), Some("binary only"))?;
            return Ok(());
        };
        match b.first() {
            Some(&HELLO) => self.on_hello(&ws, u64_at(&b, 1).unwrap_or(0)),
            Some(&PUSH) => match u32_at(&b, 1) {
                Some(id) => self.on_push(&ws, id, &b[5..]),
                None => Ok(()),
            },
            _ => Ok(()),
        }
    }

    async fn websocket_close(
        &self,
        ws: WebSocket,
        code: usize,
        _reason: String,
        _was_clean: bool,
    ) -> Result<()> {
        // Reciprocate the close; the runtime drops the socket from get_websockets().
        let code = u16::try_from(code).ok().filter(|c| *c != 1005 && *c != 1006);
        let _ = ws.close(Some(code.unwrap_or(1000)), Some("bye"));
        Ok(())
    }

    async fn websocket_error(&self, _ws: WebSocket, _error: worker::Error) -> Result<()> {
        Ok(())
    }
}

fn js_sys_random() -> f64 {
    worker::js_sys::Math::random()
}
