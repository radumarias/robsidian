//! The vault graph (row P5-06): the files and the links between them, from the `file` and
//! `link` tables, shaped by Obsidian's cheap graph filters.

use std::collections::{BTreeMap, HashMap, HashSet};

use rusqlite::{Connection, params};

use super::keys::tag_key;
use super::schema::KIND_EMBED;
use crate::api::{
    FileId, GraphEdge, GraphNode, GraphNodeKind, GraphOptions, VaultGraph, VaultPath,
};

type Res<T> = rusqlite::Result<T>;

fn bad(i: usize, what: &str, s: &str) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        i,
        rusqlite::types::Type::Text,
        format!("bad {what}: {s}").into(),
    )
}

/// What an edge points at before nodes have indexes: a file row or an unresolved name.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Target {
    File(i64),
    Unresolved(String),
}

type Counts = HashMap<(i64, Target), (u32, u32)>;

/// A file as the graph needs it.
struct FileRow {
    row: i64,
    id: FileId,
    path: VaultPath,
    name: String,
    is_note: bool,
}

/// The notes (row ids) that use `tag` or a tag nested under it.
fn tagged(conn: &Connection, tag: &str) -> Res<HashSet<i64>> {
    let key = tag_key(tag.trim().trim_start_matches('#'));
    if key.is_empty() {
        return Ok(HashSet::new());
    }
    // Children are the keys from `key/` up to `key0` ('0' follows '/').
    conn.prepare("SELECT DISTINCT note FROM tag WHERE key = ?1 OR (key >= ?2 AND key < ?3)")?
        .query_map(params![key, format!("{key}/"), format!("{key}0")], |r| {
            r.get(0)
        })?
        .collect()
}

/// The files that may be nodes, in path order.
fn files(conn: &Connection) -> Res<Vec<FileRow>> {
    conn.prepare("SELECT id, file_id, path, name, is_note FROM file ORDER BY path")?
        .query_map([], |r| {
            let id: String = r.get(1)?;
            let path: String = r.get(2)?;
            Ok(FileRow {
                row: r.get(0)?,
                id: FileId::parse(&id).map_err(|_| bad(1, "file id", &id))?,
                path: VaultPath::new(path.as_str()).map_err(|_| bad(2, "path", &path))?,
                name: r.get(3)?,
                is_note: r.get::<_, i64>(4)? != 0,
            })
        })?
        .collect()
}

/// The links of each (note, target) pair as `(links, embeds)`, between the `shown` files and
/// the unresolved names; each unresolved name with its smallest spelling.
fn count_links(
    conn: &Connection,
    options: &GraphOptions,
    shown: &HashSet<i64>,
) -> Res<(Counts, BTreeMap<String, String>)> {
    let mut counts = Counts::new();
    let mut labels: BTreeMap<String, String> = BTreeMap::new();
    let mut stmt = conn.prepare("SELECT note, kind, dst, key, target FROM link")?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let (note, kind, dst): (i64, i64, Option<i64>) = (r.get(0)?, r.get(1)?, r.get(2)?);
        if !shown.contains(&note) || dst == Some(note) {
            continue;
        }
        let target = match dst {
            Some(dst) if shown.contains(&dst) => Target::File(dst),
            Some(_) => continue,
            None => {
                let key: String = r.get(3)?;
                // A blank target is a link into the same note, which always resolves.
                if !options.show_unresolved || key.is_empty() {
                    continue;
                }
                let text: String = r.get(4)?;
                labels
                    .entry(key.clone())
                    .and_modify(|label| {
                        if text < *label {
                            label.clone_from(&text);
                        }
                    })
                    .or_insert(text);
                Target::Unresolved(key)
            }
        };
        let entry = counts.entry((note, target)).or_default();
        match kind {
            KIND_EMBED => entry.1 += 1,
            // Links and property links.
            _ => entry.0 += 1,
        }
    }
    Ok((counts, labels))
}

/// The graph of the vault under `options`.
pub(crate) fn graph(conn: &Connection, options: &GraphOptions) -> Res<VaultGraph> {
    let tagged = options
        .tag
        .as_deref()
        .map(|tag| tagged(conn, tag))
        .transpose()?;
    let files = files(conn)?;
    let shown: HashSet<i64> = files
        .iter()
        .filter(|f| {
            if f.is_note {
                tagged.as_ref().is_none_or(|t| t.contains(&f.row))
            } else {
                options.show_attachments
            }
        })
        .map(|f| f.row)
        .collect();
    let (counts, labels) = count_links(conn, options, &shown)?;

    // Who has an edge, then the nodes: files in path order, unresolved names by key.
    let mut linked_files: HashSet<i64> = HashSet::new();
    for (note, target) in counts.keys() {
        linked_files.insert(*note);
        if let Target::File(dst) = target {
            linked_files.insert(*dst);
        }
    }
    let mut nodes = Vec::new();
    let mut index: HashMap<Target, u32> = HashMap::new();
    let next = |nodes: &Vec<GraphNode>| u32::try_from(nodes.len()).unwrap_or(u32::MAX);
    for f in &files {
        if !shown.contains(&f.row) || !(options.show_orphans || linked_files.contains(&f.row)) {
            continue;
        }
        index.insert(Target::File(f.row), next(&nodes));
        nodes.push(GraphNode {
            kind: if f.is_note {
                GraphNodeKind::Note
            } else {
                GraphNodeKind::Attachment
            },
            id: Some(f.id),
            path: Some(f.path.clone()),
            label: f.name.clone(),
        });
    }
    // Every name in `labels` has an edge: it was put there with its first link.
    for (key, label) in labels {
        index.insert(Target::Unresolved(key), next(&nodes));
        nodes.push(GraphNode {
            kind: GraphNodeKind::Unresolved,
            id: None,
            path: None,
            label,
        });
    }

    let mut edges: Vec<GraphEdge> = counts
        .into_iter()
        .filter_map(|((note, target), (links, embeds))| {
            Some(GraphEdge {
                source: *index.get(&Target::File(note))?,
                target: *index.get(&target)?,
                links,
                embeds,
            })
        })
        .collect();
    edges.sort_by_key(|e| (e.source, e.target));
    Ok(VaultGraph { nodes, edges })
}
