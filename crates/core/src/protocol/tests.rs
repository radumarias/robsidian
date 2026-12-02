use std::collections::BTreeSet;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::samples;
use super::{Decoded, Dispatcher};
use crate::api::{
    ClientMessage, CoreError, ErrorCode, ErrorKind, Outcome, PROTOCOL_VERSION, Reply, Request,
    RequestClass, RequestId, Role, ServerMessage,
};
use crate::markdown::parse_note;

fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    match future.as_mut().poll(&mut cx) {
        std::task::Poll::Ready(value) => value,
        std::task::Poll::Pending => panic!("the skeleton dispatcher never waits"),
    }
}

fn round_trip<T>(values: &[T])
where
    T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug,
{
    for value in values {
        let text = serde_json::to_string(value).expect("serialize");
        let back: T = serde_json::from_str(&text).expect("deserialize from text");
        assert_eq!(&back, value, "{text}");
        let tree = serde_json::to_value(value).expect("to value");
        let back: T = serde_json::from_value(tree).expect("deserialize from value");
        assert_eq!(&back, value, "{text}");
    }
}

#[test]
fn every_message_round_trips_through_json() {
    round_trip(&samples::client_messages());
    round_trip(&samples::server_messages());
    round_trip(&samples::tab_messages());
    round_trip(&samples::control_messages());
}

#[test]
fn samples_cover_the_catalogue_in_order() {
    let requests = samples::requests();
    let specs: Vec<_> = requests.iter().map(Request::spec).collect();
    assert_eq!(specs, Request::CATALOGUE);
    for request in &requests {
        let tag = serde_json::to_value(request).unwrap()["type"].clone();
        assert_eq!(tag, json!(request.type_name()));
    }
}

#[test]
fn reply_types_named_by_requests_exist_and_are_all_used() {
    let replies = samples::replies();
    let reply_types: BTreeSet<_> = replies.iter().map(Reply::type_name).collect();
    for reply in &replies {
        let tag = serde_json::to_value(reply).unwrap()["type"].clone();
        assert_eq!(tag, json!(reply.type_name()));
    }
    let named: BTreeSet<_> = samples::requests()
        .iter()
        .map(Request::reply_type)
        .collect();
    assert_eq!(named, reply_types);
}

#[test]
fn classes_and_the_editor_host_subset_follow_the_note() {
    let of = |class| {
        samples::requests()
            .iter()
            .filter(|r| r.class() == class)
            .map(Request::type_name)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        of(RequestClass::Local),
        ["listVaults", "createVault", "deleteVault", "parseMarkdown"]
    );
    assert_eq!(
        of(RequestClass::Session),
        [
            "openVault",
            "closeVault",
            "openDoc",
            "applyUpdate",
            "closeDoc",
            "subscribe",
            "unsubscribe"
        ]
    );
    assert_eq!(
        of(RequestClass::Read),
        [
            "vaultInfo",
            "list",
            "entry",
            "idForPath",
            "listFiles",
            "readText",
            "readBytes",
            "readFileRange",
            "metadata"
        ]
    );
    let editor_host: Vec<_> = samples::requests()
        .iter()
        .filter(|r| r.on_editor_host())
        .map(Request::type_name)
        .collect();
    assert_eq!(
        editor_host,
        [
            "entry",
            "idForPath",
            "readText",
            "metadata",
            "openDoc",
            "applyUpdate",
            "closeDoc"
        ]
    );
}

#[test]
fn shapes_follow_the_note() {
    let hello = ClientMessage::Hello {
        protocol_version: PROTOCOL_VERSION,
    };
    assert_eq!(
        serde_json::to_value(&hello).unwrap(),
        json!({ "type": "hello", "protocolVersion": 1 })
    );

    let write = ClientMessage::Request {
        id: RequestId(4),
        request: Request::WriteFile {
            path: samples::path("a.md"),
            bytes: vec![1, 2],
            overwrite: false,
            modified: None,
        },
    };
    assert_eq!(
        serde_json::to_value(&write).unwrap(),
        json!({
            "type": "request",
            "id": 4,
            "request": {
                "type": "writeFile",
                "path": "a.md",
                "bytes": [1, 2],
                "overwrite": false,
                "modified": null,
            },
        })
    );

    let reply = ServerMessage::Reply {
        id: RequestId(4),
        outcome: Outcome::Ok {
            value: Reply::MaybeFileId { value: None },
        },
    };
    assert_eq!(
        serde_json::to_value(&reply).unwrap(),
        json!({
            "type": "reply",
            "id": 4,
            "outcome": { "status": "ok", "value": { "type": "maybeFileId", "value": null } },
        })
    );

    let meta = serde_json::to_value(samples::note_metadata()).unwrap();
    for key in ["frontmatterTags", "propertyLinks", "blockIds"] {
        assert!(meta.get(key).is_some(), "{key} in {meta}");
    }
}

fn decode(core: &Dispatcher, value: &Value) -> Decoded {
    core.decode(|| value)
}

fn answer_error(decoded: Decoded) -> (RequestId, CoreError) {
    match decoded {
        Decoded::Answer(ServerMessage::Reply {
            id,
            outcome: Outcome::Err { error },
        }) => (id, error),
        other => panic!("expected an error reply, got {other:?}"),
    }
}

#[test]
fn two_stage_parsing() {
    let core = Dispatcher::new(samples::epoch());

    let good = json!({ "type": "request", "id": 1, "request": { "type": "vaultInfo" } });
    assert_eq!(
        decode(&core, &good),
        Decoded::Message(ClientMessage::Request {
            id: RequestId(1),
            request: Request::VaultInfo,
        })
    );

    let unknown = json!({ "type": "request", "id": 2, "request": { "type": "fromTheFuture" } });
    let (id, error) = answer_error(decode(&core, &unknown));
    assert_eq!(id, RequestId(2));
    assert_eq!(error.kind(), ErrorKind::Unsupported);
    assert_eq!(error.fields().code, ErrorCode::UnknownRequest);

    let bad =
        json!({ "type": "request", "id": 3, "request": { "type": "readText", "id": "nope" } });
    let (id, error) = answer_error(decode(&core, &bad));
    assert_eq!(id, RequestId(3));
    assert_eq!(error.kind(), ErrorKind::Invalid);
    assert_eq!(error.fields().code, ErrorCode::BadMessage);
    assert!(error.fields().detail.is_some());
    assert_eq!(error.fields().message, "invalid input (badMessage)");

    let no_request = json!({ "type": "request", "id": 4 });
    let (_, error) = answer_error(decode(&core, &no_request));
    assert_eq!(error.fields().code, ErrorCode::BadMessage);

    let new_envelope = json!({ "type": "subscribeAll", "id": 5 });
    let (id, error) = answer_error(decode(&core, &new_envelope));
    assert_eq!(id, RequestId(5));
    assert_eq!(error.fields().code, ErrorCode::UnknownRequest);

    let hello = json!({ "type": "hello", "protocolVersion": "two" });
    assert_eq!(
        decode(&core, &hello),
        Decoded::Answer(ServerMessage::ReloadRequired {
            protocol_version: PROTOCOL_VERSION
        })
    );

    assert_eq!(core.dropped(), 0);
    for dropped in [
        json!({ "type": "request", "request": { "type": "vaultInfo", "extra": 1 }, "id": "x" }),
        json!({ "type": "cancel", "id": "x" }),
        json!({ "id": 6 }),
        json!(42),
    ] {
        assert_eq!(decode(&core, &dropped), Decoded::Dropped, "{dropped}");
    }
    assert_eq!(core.dropped(), 4);
}

#[test]
fn hello_answers_ready_or_reload() {
    let core = Dispatcher::new(samples::epoch());
    let ready = block_on(core.handle(ClientMessage::Hello {
        protocol_version: PROTOCOL_VERSION,
    }));
    assert_eq!(
        ready,
        Some(ServerMessage::Ready {
            protocol_version: PROTOCOL_VERSION,
            core_version: env!("CARGO_PKG_VERSION").to_owned(),
            epoch: samples::epoch(),
            role: Role::Leader,
        })
    );
    assert_eq!(
        core.hello(PROTOCOL_VERSION + 4),
        ServerMessage::ReloadRequired {
            protocol_version: PROTOCOL_VERSION + 4
        }
    );
    assert_eq!(
        core.hello(0),
        ServerMessage::ReloadRequired {
            protocol_version: PROTOCOL_VERSION
        }
    );
}

#[test]
fn dispatch_parses_markdown_and_refuses_the_rest() {
    let core = Dispatcher::new(samples::epoch());
    for message in samples::client_messages() {
        let ClientMessage::Request { id, request } = message.clone() else {
            continue;
        };
        let answer = block_on(core.handle(message)).expect("a request is answered");
        let ServerMessage::Reply { id: got, outcome } = answer else {
            panic!("expected a reply");
        };
        assert_eq!(got, id);
        match (request, outcome) {
            (Request::ParseMarkdown { text }, Outcome::Ok { value }) => {
                let mut expected = parse_note(&text);
                expected.to_utf16(&text);
                assert_eq!(
                    value,
                    Reply::NoteMetadata {
                        value: Box::new(expected)
                    }
                );
            }
            (request, Outcome::Err { error }) => {
                assert_eq!(error.kind(), ErrorKind::Unsupported, "{request:?}");
                assert_eq!(error.fields().code, ErrorCode::Capability);
            }
            (request, outcome) => panic!("{request:?} gave {outcome:?}"),
        }
    }
    assert_eq!(
        block_on(core.handle(ClientMessage::Cancel { id: RequestId(1) })),
        None
    );
}

#[test]
fn the_sample_note_fills_every_part_of_the_metadata() {
    let meta = samples::note_metadata();
    let frontmatter = meta.frontmatter.as_ref().expect("frontmatter");
    assert!(frontmatter.error.is_none(), "{:?}", frontmatter.error);
    assert!(frontmatter.properties.len() >= 9);
    assert!(meta.title.is_some());
    assert_ne!(meta.aliases.len(), 0, "aliases");
    assert_ne!(meta.frontmatter_tags.len(), 0, "frontmatter_tags");
    assert_ne!(meta.tags.len(), 0, "tags");
    assert_ne!(meta.links.len(), 0, "links");
    assert_ne!(meta.embeds.len(), 0, "embeds");
    assert_ne!(meta.property_links.len(), 0, "property_links");
    assert_ne!(meta.headings.len(), 0, "headings");
    assert_ne!(meta.block_ids.len(), 0, "block_ids");
    assert_ne!(meta.callouts.len(), 0, "callouts");
    assert!(meta.tasks.len() >= 3);
}

#[test]
fn parse_markdown_replies_with_utf16_ranges() {
    let core = Dispatcher::new(samples::epoch());
    let text = "😀 é #tag\n".to_owned();
    let Ok(Reply::NoteMetadata { value }) =
        block_on(core.dispatch(Request::ParseMarkdown { text: text.clone() }))
    else {
        panic!("expected metadata");
    };
    let units: Vec<u16> = text.encode_utf16().collect();
    let span = value.tags[0].span;
    assert_eq!(
        String::from_utf16_lossy(&units[span.start..span.end]),
        "#tag"
    );
}
