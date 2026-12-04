//! The joiner's side of attaching to sync (P1-02d; the plan's "Attaching (P1-02d)"): the
//! provisional vault is planned against the shared vault by [`plan_join`], and the plan is
//! committed in one private-state transaction. Files then follow the view through the op
//! log, as after any remote change, so a crash before the commit leaves the provisional
//! vault as it was and one after it is finished at open.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use super::model::{self, Model};
use super::persist::{self, Commit, DocKey, Row, Source, StoredDoc};
use super::replica::SyncItem;
use super::{Vault, VaultInner, after, flush};
use crate::api::{ErrorCode, FileId, LineageId, Origin, VaultPath};
use crate::env::Env;
use crate::error::{Error, Result, Target};
use crate::model::client;
use crate::model::envelope::Envelope;
use crate::model::genesis::genesis_update;
use crate::model::join::{
    JoinPlan, LocalNote, LocalPlan, NotePlan, Provisional, Record, Rule, Shared, plan_join,
};
use crate::model::text::Applied;
use crate::model::vaultdoc::Remembered;

/// What a join did: the plan without its bytes.
#[derive(Clone, Default, PartialEq, Debug)]
pub(crate) struct JoinReport {
    /// The rule each matched note took, and the hunks R2 applied, by shared id.
    pub(crate) rules: BTreeMap<FileId, (Rule, Vec<Applied>)>,
    /// Each local id the join replaced, to the shared entry it became.
    pub(crate) aliases: BTreeMap<FileId, FileId>,
    /// The conflict copies, in path order.
    pub(crate) copies: Vec<(FileId, VaultPath)>,
    /// Shared notes the joiner trashed (step 6).
    pub(crate) trashed: Vec<FileId>,
    /// The joiner's folders step 4 paired through notes, or below such a pair (P1-02o),
    /// at their paths before the join.
    pub(crate) through: BTreeSet<VaultPath>,
}

impl JoinReport {
    /// The rule `shared` took.
    #[cfg(test)]
    pub(crate) fn rule(&self, shared: FileId) -> Option<Rule> {
        self.rules.get(&shared).map(|(rule, _)| *rule)
    }

    /// The hunks R2 applied to `shared`.
    #[cfg(test)]
    pub(crate) fn applied(&self, shared: FileId) -> &[Applied] {
        self.rules.get(&shared).map_or(&[], |(_, a)| a.as_slice())
    }
}

/// A join is refused on a vault that is attached already or cannot write.
fn refuse(cx: &VaultInner, m: &Model) -> Result<()> {
    cx.check_writable(m)?;
    if m.attached {
        return Err(Error::Invalid {
            code: ErrorCode::VaultMismatch,
            target: Target::None,
        });
    }
    Ok(())
}

/// The shared vault from the creator's items: each document's updates merged.
fn shared_of(items: Vec<SyncItem>) -> Result<Shared> {
    let mut vault: Vec<Vec<u8>> = Vec::new();
    let mut notes: BTreeMap<FileId, Vec<Vec<u8>>> = BTreeMap::new();
    for item in items {
        match item {
            SyncItem::Vault(update) => vault.push(update),
            SyncItem::Note(id, update) => notes.entry(id).or_default().push(update),
        }
    }
    let merge = |updates: &[Vec<u8>]| client::merge(updates.iter().map(Vec::as_slice));
    Ok(Shared {
        vault: merge(&vault)?,
        notes: notes
            .iter()
            .map(|(id, u)| Ok((*id, merge(u)?)))
            .collect::<Result<_>>()?,
    })
}

/// The provisional vault as this device holds it: its documents from private state, which
/// memory is in step with once a flow holds the lock.
async fn provisional(m: &Model) -> Result<Provisional> {
    let ids: Vec<FileId> = m.stored.iter().copied().collect();
    let docs: Vec<(FileId, StoredDoc)> = m
        .state
        .read(move |conn| {
            let mut out = Vec::new();
            for id in ids {
                if let Some(doc) = persist::load_doc(conn, DocKey::Note(id))? {
                    out.push((id, doc));
                }
            }
            Ok::<_, Error>(out)
        })
        .await?;
    let mut notes = BTreeMap::new();
    for (id, doc) in docs {
        let state = client::merge(
            core::iter::once(doc.base.as_slice()).chain(doc.tail.iter().map(|(_, d)| d.as_slice())),
        )?;
        let first = doc
            .first_text
            .and_then(|bytes| String::from_utf8(bytes).ok());
        notes.insert(id, LocalNote { state, first });
    }
    let records = m
        .files
        .iter()
        .filter(|(_, r)| r.path.is_some())
        .map(|(id, r)| {
            (
                *id,
                Record {
                    hash: r.hash,
                    size: r.stat.size,
                },
            )
        })
        .collect();
    Ok(Provisional {
        snapshot: m.vault.snapshot.clone(),
        view: m.vault.view.clone(),
        notes,
        records,
    })
}

/// What a join commits, and what it gives back.
struct JoinRows {
    rows: Vec<Row>,
    report: JoinReport,
    /// The envelope hints of R3's shared notes: the local file's envelope goes to the
    /// copy with the file, and the shared note's first write takes it too, so the file at
    /// the path keeps its line endings and BOM.
    hints: Vec<(FileId, Hint)>,
}

/// An envelope and the text it was read with.
type Hint = (Envelope, String);

/// The rows that apply `plan`, in one transaction that ends with `SetAttached`.
fn join_rows(m: &Model, plan: &JoinPlan, shared: &Shared) -> JoinRows {
    let mut out = JoinRows {
        rows: vec![Row::ReplaceDoc {
            doc: DocKey::Vault,
            lineage: None,
            base: shared.vault.clone(),
            tail: vec![plan.vault.clone()],
        }],
        report: JoinReport {
            rules: plan.rules.clone(),
            copies: plan.copies.iter().map(|c| (c.id, c.path.clone())).collect(),
            trashed: plan.trashed.clone(),
            through: plan
                .through
                .iter()
                .filter_map(|l| m.vault.view.folders.get(l).cloned())
                .collect(),
            ..JoinReport::default()
        },
        hints: Vec::new(),
    };
    let kept = doc_rows(&mut out.rows, plan, shared, &*m.env);
    local_rows(&mut out, m, plan, &kept);
    for (l, s) in &plan.folders {
        if let Some(path) = m.folders.get(l) {
            out.rows.push(Row::DeleteFolder(*l));
            out.rows.push(Row::PutFolder(*s, path.clone()));
        }
    }
    if !out.report.copies.is_empty() {
        out.rows.push(Row::JoinCopies(out.report.copies.clone()));
    }
    out.rows.push(Row::SetAttached(true));
    out
}

/// The note documents' rows: R0's re-keyed with what it applies, R1's and R2's taken,
/// every other shared document as received, and each note copy's new one. Returns the
/// local documents R0 keeps.
fn doc_rows(
    rows: &mut Vec<Row>,
    plan: &JoinPlan,
    shared: &Shared,
    env: &dyn Env,
) -> BTreeSet<FileId> {
    let mut kept = BTreeSet::new();
    for (s, note) in &plan.notes {
        match note {
            NotePlan::KeepLocal { local, apply } => {
                kept.insert(*local);
                rows.push(Row::RekeyDoc {
                    from: *local,
                    to: *s,
                });
                if let Some(update) = apply {
                    rows.push(Row::Commit(Commit {
                        doc: DocKey::Note(*s),
                        update: update.clone(),
                        source: Source::Received,
                        first_text: None,
                        remembered: None,
                        session: None,
                    }));
                }
            }
            NotePlan::Take { base, tail, .. } => rows.push(Row::ReplaceDoc {
                doc: DocKey::Note(*s),
                lineage: Some(LineageId::generate(env)),
                base: base.clone(),
                tail: tail.clone(),
            }),
            NotePlan::TakeWithCopy { .. } => {}
        }
    }
    // Every other shared note document is stored as received: unmatched notes, R3's,
    // members (P4-02's row: every device holds every member's document) and tombstones.
    for (id, update) in &shared.notes {
        if matches!(
            plan.notes.get(id),
            Some(NotePlan::KeepLocal { .. } | NotePlan::Take { .. })
        ) {
            continue;
        }
        rows.push(Row::ReplaceDoc {
            doc: DocKey::Note(*id),
            lineage: Some(LineageId::generate(env)),
            base: update.clone(),
            tail: Vec::new(),
        });
    }
    for copy in &plan.copies {
        if let Some(text) = &copy.text {
            rows.push(Row::ReplaceDoc {
                doc: DocKey::Note(copy.id),
                lineage: Some(LineageId::generate(env)),
                base: genesis_update(text),
                tail: Vec::new(),
            });
        }
    }
    kept
}

/// Each local entry's rows: its record re-keyed, given to its copy or dropped, its
/// document dropped unless R0 keeps it, and its alias.
fn local_rows(out: &mut JoinRows, m: &Model, plan: &JoinPlan, kept: &BTreeSet<FileId>) {
    for (l, local) in &plan.local {
        let record = m.files.get(l).cloned();
        let alias = match local {
            LocalPlan::Kept => continue,
            LocalPlan::Matched(s) => {
                if let Some(record) = record {
                    out.rows.push(Row::DeleteFile(*l));
                    out.rows.push(Row::PutFile(*s, record));
                }
                Some(*s)
            }
            LocalPlan::Copied { alias, copy } => {
                if let Some(record) = record {
                    if let Some(c) = plan.copies.iter().find(|c| c.id == *copy)
                        && let Some(text) = &c.text
                        && matches!(plan.notes.get(alias), Some(NotePlan::TakeWithCopy { .. }))
                    {
                        let envelope = record.envelope.clone().unwrap_or_default();
                        out.hints.push((*alias, (envelope, text.clone())));
                    }
                    out.rows.push(Row::DeleteFile(*l));
                    out.rows.push(Row::PutFile(*copy, record));
                }
                Some(*alias)
            }
            LocalPlan::Dropped(alias) => {
                if record.is_some() {
                    out.rows.push(Row::DeleteFile(*l));
                }
                *alias
            }
        };
        if m.stored.contains(l) && !kept.contains(l) {
            out.rows.push(Row::DropDoc(*l));
        }
        if let Some(to) = alias {
            out.rows.push(Row::PutAlias(*l, to));
            // The note's proposals follow it to its shared id, in the same transaction
            // (docs/design/agent-tools.md, "Where proposals live").
            if m.track.proposals.files.contains(l) {
                out.rows.push(Row::RekeyProposals(*l, to));
            }
            out.report.aliases.insert(*l, to);
        }
    }
}

/// The join under the lock.
async fn join(cx: &Arc<VaultInner>, m: &mut Model, items: Vec<SyncItem>) -> Result<JoinReport> {
    refuse(cx, m)?;
    // Local twin merges written, every note's file written: the plan reads the texts the
    // files hold.
    after::after_change(cx, m, Origin::Disk).await?;
    flush::flush_all(cx, m).await?;
    let unwritten = m.dirty.iter().any(|id| {
        m.vault.view.files.contains_key(id) && m.files.get(id).is_some_and(|r| !r.suspended)
    });
    if unwritten {
        return Err(Error::Busy);
    }
    let shared = shared_of(items)?;
    let local = provisional(m).await?;
    let env = Arc::clone(&m.env);
    let plan = plan_join(&local, &shared, m.case, &*env)?;
    let JoinRows {
        mut rows,
        report,
        hints,
    } = join_rows(m, &plan, &shared);
    // The provisional vault's renames reach no other device: no rewrite of theirs is
    // mended (P1-08c).
    rows.push(Row::ClearJournal);
    // Built before the commit, so nothing can fail between the commit and memory. Nothing
    // is remembered for the shared document: `ReplaceDoc` drops what was remembered for the
    // provisional one (P1-02p).
    let vault = model::load_vault(
        &*env,
        Some(&StoredDoc {
            lineage: None,
            base: shared.vault.clone(),
            candidate: None,
            first_text: None,
            tail: vec![(0, plan.vault.clone())],
        }),
        &Remembered::new(),
    )?;
    // A failed commit loads the vault document and the touched notes again from state:
    // memory stays the provisional vault's.
    m.commit(rows).await?;
    m.vault = model::VaultDocState {
        view: core::mem::take(&mut m.vault.view),
        index: core::mem::take(&mut m.vault.index),
        ..vault
    };
    // A folder the join paired keeps its place in the last events' view under the shared
    // id, so that a client hears of it as a rename, not a delete and a create (P1-02o, the
    // advisor's N7). A folder paired by its exact path has one path on both sides, and no
    // event; one paired by key (`projects` and `Projects`) is heard as a rename too.
    for (l, s) in &plan.folders {
        if let Some(path) = m.track.emitted.folders.remove(l) {
            m.track.emitted.folders.entry(*s).or_insert(path);
        }
    }
    let known: BTreeSet<FileId> = m.vault.snapshot.files.keys().copied().collect();
    m.hints.retain(|id, _| known.contains(id));
    for (id, hint) in hints {
        m.hints.insert(id, hint);
    }
    // The join is done: what follows only brings the files in line, and a failure there
    // is retried by the next change or at open.
    if let Err(error) = after::after_change(cx, m, Origin::Sync).await {
        cx.warn(&error);
    }
    if let Err(error) = flush::flush_all(cx, m).await {
        cx.warn(&error);
    }
    if let Some((_, first)) = report.copies.first() {
        cx.warn(&copies_warning(first.clone()));
    }
    Ok(report)
}

/// The one `conflictCopy` warning of a join: the first copy's path.
pub(crate) fn copies_warning(first: VaultPath) -> Error {
    Error::Conflict {
        code: ErrorCode::ConflictCopy,
        target: Target::Path(first),
    }
}

#[allow(dead_code, reason = "the seam P4-08 builds on; the tests call each")]
impl Vault {
    /// Attaches this provisional vault to a shared vault that is already synced: `items`
    /// are the shared vault document and every note document, as the first download
    /// brings them. Refused on an attached or read-only vault, and, retryably
    /// (`busy`), while a note cannot be written first or a matched note's document is
    /// missing.
    pub(crate) async fn attach_as_joiner(&self, items: Vec<SyncItem>) -> Result<JoinReport> {
        let cx = self.inner();
        cx.check_open()?;
        {
            let m = cx.lock_model().await;
            refuse(cx, &m)?;
        }
        // Matching step 1: the provisional state is current.
        self.rescan().await?;
        cx.run(move |cx| async move {
            let mut m = cx.lock_model().await;
            join(&cx, &mut m, items).await
        })
        .await
    }

    /// The conflict copies the join made and nobody acknowledged yet, in path order.
    pub(crate) async fn join_copies(&self) -> Result<Vec<(FileId, VaultPath)>> {
        self.inner().check_open()?;
        self.inner().config.state.read(persist::join_copies).await
    }

    /// Forgets the join's conflict copies: their warning is not sent again at open.
    pub(crate) async fn acknowledge_join(&self) -> Result<()> {
        self.inner()
            .run(|cx| async move {
                let mut m = cx.lock_model().await;
                m.commit(vec![Row::AckJoin]).await.map(|_| ())
            })
            .await
    }
}
