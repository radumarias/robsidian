//! Property edits through the vault (P5-05): the edit is made on the note's Yjs document,
//! sessions hear it, the index follows (property search), and the file follows.

use super::sessions::Editor;
use super::*;
use crate::api::{ErrorCode, ErrorKind, Origin, PropertyKind, PropertyOp};
use crate::markdown::PropertyValue;
use crate::query::{QueryOrder, QueryReply, QueryRequest};

const NOTE: &str =
    "---\n# kept\ntitle: Plan\nstatus: draft # open\ntags:\n  - a\n  - b\n---\n\nBody [[Other]]\n";

fn string(s: &str) -> PropertyValue {
    PropertyValue::String(s.to_owned())
}

#[test]
fn an_edit_changes_only_the_property_and_reaches_sessions_index_and_file() {
    let env = env(930);
    for backend in [Backend::Memory, Backend::Colocated] {
        let d = Device::new(&env, backend);
        let id = d.create("Plan.md", NOTE);
        d.settle();
        let mut editor = Editor::open(&d, id);

        let read = d.run(d.vault.note_properties(id)).unwrap();
        let kinds: Vec<_> = read
            .properties
            .iter()
            .map(|p| (p.name.as_str(), p.kind))
            .collect();
        assert_eq!(
            kinds,
            [
                ("title", PropertyKind::Text),
                ("status", PropertyKind::Text),
                ("tags", PropertyKind::List)
            ]
        );

        let after = d
            .run(d.vault.property_edit(
                id,
                PropertyOp::Set {
                    name: "status".to_owned(),
                    value: string("done"),
                },
            ))
            .unwrap();
        d.settle();
        assert_eq!(after.properties[1].value, string("done"));
        assert_eq!(
            d.text(id),
            NOTE.replace("status: draft # open", "status: done # open")
        );
        assert_eq!(after, d.run(d.vault.note_properties(id)).unwrap());
        // The open session received it as a local edit.
        assert_eq!(editor.receive(&d), [Origin::Local]);
        assert_eq!(editor.string(), d.text(id));

        // The index answers the new value, and not the old one.
        let hits = |q: &str| {
            let QueryReply::Hits { hits, .. } = d
                .run(d.vault.query(QueryRequest {
                    query: q.to_owned(),
                    match_case: false,
                    order: QueryOrder::Path,
                    limit: 10,
                }))
                .unwrap()
            else {
                panic!("{q}")
            };
            hits.len()
        };
        assert_eq!(hits("[status:done]"), 1);
        assert_eq!(hits("[status:draft]"), 0);
        assert_eq!(hits("[tags:b]"), 1);

        d.run(d.vault.property_edit(
            id,
            PropertyOp::Rename {
                from: "tags".to_owned(),
                to: "labels".to_owned(),
            },
        ))
        .unwrap();
        d.run(d.vault.property_edit(
            id,
            PropertyOp::Delete {
                name: "title".to_owned(),
            },
        ))
        .unwrap();
        d.run(d.vault.property_edit(
            id,
            PropertyOp::SetType {
                name: "labels".to_owned(),
                kind: PropertyKind::Text,
            },
        ))
        .unwrap();
        d.settle();
        assert_eq!(
            d.text(id),
            "---\n# kept\nstatus: done # open\nlabels: a, b\n---\n\nBody [[Other]]\n"
        );
        assert_eq!(hits("[labels:b]"), 1);
        assert_eq!(hits("[tags]"), 0);
    }
}

#[test]
fn bad_edits_are_invalid_and_change_nothing() {
    let env = env(931);
    let d = Device::new(&env, Backend::Memory);
    let id = d.create("Plan.md", NOTE);
    let broken = d.create("Broken.md", "---\ntags: [a\n---\n");
    d.settle();
    for (note, op) in [
        (
            id,
            PropertyOp::Delete {
                name: "nope".to_owned(),
            },
        ),
        (
            id,
            PropertyOp::Rename {
                from: "title".to_owned(),
                to: "status".to_owned(),
            },
        ),
        (
            id,
            PropertyOp::Set {
                name: " ".to_owned(),
                value: string("x"),
            },
        ),
        (
            broken,
            PropertyOp::Set {
                name: "a".to_owned(),
                value: string("x"),
            },
        ),
    ] {
        let err = d.run(d.vault.property_edit(note, op)).unwrap_err();
        let fields = crate::api::CoreError::from(&err);
        assert_eq!(
            (fields.kind(), fields.fields().code),
            (ErrorKind::Invalid, ErrorCode::BadPropertyEdit)
        );
    }
    assert_eq!(d.text(id), NOTE);
}
