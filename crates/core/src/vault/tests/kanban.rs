//! Board edits through the vault (P5-04b): the operations' text edits are made on the
//! note's Yjs document, sessions hear them, and the file follows.

use super::sessions::Editor;
use super::*;
use crate::api::{ErrorCode, ErrorKind, KanbanOp, Origin};
use crate::kanban::parse_board;

const BOARD: &str = "---\n\nkanban-plugin: board\n\n---\n\n## Todo\n\n- [ ] one\n- [ ] two\n  not indented enough\n\n\n\n## Done\n\n**Complete**\n- [x] three\n\n\n\n%% kanban:settings\n```\n{\"kanban-plugin\":\"board\"}\n```\n%%\n";

fn move_card(from: (u32, u32), to: (u32, u32)) -> KanbanOp {
    KanbanOp::MoveCard {
        from_lane: from.0,
        from_card: from.1,
        to_lane: to.0,
        to_card: to.1,
    }
}

fn lines(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

#[test]
fn a_note_is_read_as_a_board_only_with_the_frontmatter() {
    let env = env(900);
    let d = Device::new(&env, Backend::Memory);
    let plain = d.create("Plain.md", "# Plain\n\n- [ ] a\n");
    let board = d.create("Board.md", BOARD);
    d.settle();
    assert_eq!(d.run(d.vault.kanban_board(plain)).unwrap(), None);
    let b = d.run(d.vault.kanban_board(board)).unwrap().unwrap();
    let titles: Vec<_> = b.lanes.iter().map(|l| l.title.as_str()).collect();
    assert_eq!(titles, ["Todo", "Done"]);
    assert_eq!(b.lanes[0].cards[1].text, "two\nnot indented enough");
    assert!(b.lanes[1].complete && b.lanes[1].cards[0].checked);
    // The same text has the same revision, another text another.
    let again = d.run(d.vault.kanban_board(board)).unwrap().unwrap();
    assert_eq!(b.rev, again.rev);
}

#[test]
fn a_move_changes_only_the_card_lines_and_reaches_the_sessions_and_the_file() {
    let env = env(901);
    for backend in [Backend::Memory, Backend::Colocated] {
        let d = Device::new(&env, backend);
        let id = d.create("Board.md", BOARD);
        d.settle();
        let mut editor = Editor::open(&d, id);
        let before = d.run(d.vault.kanban_board(id)).unwrap().unwrap();

        let after = d
            .run(
                d.vault
                    .kanban_edit(id, before.rev.clone(), move_card((0, 1), (1, 0))),
            )
            .unwrap();
        d.settle();

        let text = d.text(id);
        let expected = parse_board(BOARD)
            .unwrap()
            .move_card(0, 1, 1, 0)
            .map(|e| crate::kanban::apply_edits(BOARD, &e))
            .unwrap();
        assert_eq!(text, expected);
        // Only the moved card's lines left their place: every other line is where it was,
        // in order, and the card (checked, as the lane says) is in its new lane.
        let (old, new) = (lines(BOARD), lines(&text));
        let kept: Vec<&str> = old
            .iter()
            .copied()
            .filter(|l| !["- [ ] two\n", "  not indented enough\n"].contains(l))
            .collect();
        let rest: Vec<&str> = new
            .iter()
            .copied()
            .filter(|l| !["- [x] two\n", "  not indented enough\n"].contains(l))
            .collect();
        assert_eq!(rest, kept);
        let board = parse_board(&text).unwrap();
        assert_eq!(board.lanes[0].cards.len(), 1);
        assert_eq!(board.lanes[1].cards[0].text, "two\nnot indented enough");
        assert!(board.lanes[1].cards[0].checked());
        // The reply is the board after the edit, with its new revision.
        assert_eq!(after.lanes[1].cards.len(), 2);
        assert_ne!(after.rev, before.rev);
        assert_eq!(
            after,
            d.run(d.vault.kanban_board(id)).unwrap().unwrap(),
            "the reply is what a read gives"
        );

        // The open session hears one update from the core, and holds the same text.
        let origins = editor.receive(&d);
        assert_eq!(origins, [Origin::Local]);
        assert_eq!(editor.string(), text);
        if backend == Backend::Colocated {
            assert_eq!(d.file("Board.md").as_deref(), Some(text.as_str()));
        }
    }
}

#[test]
fn every_operation_leaves_a_board_that_parses() {
    let env = env(902);
    let d = Device::new(&env, Backend::Memory);
    let id = d.create("Board.md", BOARD);
    d.settle();
    let mut rev = d.run(d.vault.kanban_board(id)).unwrap().unwrap().rev;
    let ops = [
        KanbanOp::AddCard {
            lane: 0,
            at: None,
            text: "four\nmore".to_owned(),
        },
        KanbanOp::EditCard {
            lane: 0,
            card: 0,
            text: "uno".to_owned(),
        },
        KanbanOp::SetChecked {
            lane: 0,
            card: 0,
            checked: true,
        },
        move_card((0, 0), (0, 2)),
        KanbanOp::MoveLane { from: 0, to: 1 },
    ];
    for op in ops {
        let b = d.run(d.vault.kanban_edit(id, rev, op)).unwrap();
        rev = b.rev;
        d.settle();
        let text = d.text(id);
        assert!(parse_board(&text).is_some(), "{text}");
        assert!(text.ends_with("%%\n"));
    }
    let b = d.run(d.vault.kanban_board(id)).unwrap().unwrap();
    let titles: Vec<_> = b.lanes.iter().map(|l| l.title.as_str()).collect();
    assert_eq!(titles, ["Done", "Todo"]);
    let todo: Vec<_> = b.lanes[1].cards.iter().map(|c| c.text.as_str()).collect();
    assert_eq!(todo, ["two\nnot indented enough", "four\nmore", "uno"]);
    assert!(b.lanes[1].cards[2].checked);
}

#[test]
fn bad_edits_are_refused_and_change_nothing() {
    let env = env(903);
    let d = Device::new(&env, Backend::Memory);
    let id = d.create("Board.md", BOARD);
    let plain = d.create("Plain.md", "text\n");
    d.settle();
    let rev = d.run(d.vault.kanban_board(id)).unwrap().unwrap().rev;
    let code = |r: crate::Result<crate::api::KanbanBoard>| {
        let e = r.unwrap_err();
        (e.kind(), e.code())
    };
    assert_eq!(
        code(
            d.run(
                d.vault
                    .kanban_edit(id, rev.clone(), move_card((0, 0), (9, 0)))
            )
        ),
        (ErrorKind::Invalid, ErrorCode::BadBoardEdit)
    );
    assert_eq!(
        code(d.run(d.vault.kanban_edit(
            id,
            rev.clone(),
            KanbanOp::AddCard {
                lane: 0,
                at: None,
                text: " ".to_owned()
            }
        ))),
        (ErrorKind::Invalid, ErrorCode::BadBoardEdit)
    );
    assert_eq!(
        code(
            d.run(
                d.vault
                    .kanban_edit(plain, rev.clone(), move_card((0, 0), (0, 1)))
            )
        ),
        (ErrorKind::Invalid, ErrorCode::NotABoard)
    );
    // A change the client has not seen: the stale revision is a conflict.
    d.run(
        d.vault
            .kanban_edit(id, rev.clone(), move_card((0, 0), (1, 0))),
    )
    .unwrap();
    d.settle();
    let moved = d.text(id);
    assert_eq!(
        code(d.run(d.vault.kanban_edit(id, rev, move_card((0, 0), (1, 0))))),
        (ErrorKind::Conflict, ErrorCode::BoardChanged)
    );
    assert_eq!(d.text(id), moved);
}

#[test]
fn a_read_only_vault_refuses_the_edit() {
    let env = env(904);
    let d = Device::new(&env, Backend::Memory);
    let id = d.create("Board.md", BOARD);
    d.settle();
    let rev = d.run(d.vault.kanban_board(id)).unwrap().unwrap().rev;
    d.run(async { d.vault.inner().model.lock().await.read_only = true });
    let e = d
        .run(d.vault.kanban_edit(id, rev, move_card((0, 0), (1, 0))))
        .unwrap_err();
    assert_eq!(e.code(), ErrorCode::ReadOnlyVault);
    assert_eq!(d.text(id), BOARD);
}
