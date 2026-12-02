//! Link resolution on an open vault.

use std::collections::HashMap;

use super::{
    Fragment, LinkIndex, LinkOrigin, Resolution, ResolvedLink, check_fragment, target_text,
};
use crate::Vault;
use crate::api::{FileId, VaultPath};
use crate::error::Result;
use crate::markdown::{Link, LinkTarget, NoteMetadata, parse_note};

/// The vault's files at one moment, and the notes read so far.
pub(super) struct Resolver<'a> {
    pub(super) vault: &'a Vault,
    pub(super) index: LinkIndex,
    pub(super) ids: HashMap<VaultPath, FileId>,
    /// Parsed notes, `None` for one that could not be read as text.
    notes: HashMap<VaultPath, Option<NoteMetadata>>,
}

impl<'a> Resolver<'a> {
    pub(super) async fn new(vault: &'a Vault) -> Result<Self> {
        vault.inner().check_open()?;
        let ids: HashMap<VaultPath, FileId> = {
            let m = vault.inner().model.lock().await;
            m.vault
                .view
                .files
                .iter()
                .map(|(id, path)| (path.clone(), *id))
                .collect()
        };
        Ok(Self {
            vault,
            index: LinkIndex::new(ids.keys()),
            ids,
            notes: HashMap::new(),
        })
    }

    /// The note's metadata, read once.
    async fn note(&mut self, path: &VaultPath) -> Option<&NoteMetadata> {
        if !self.notes.contains_key(path) {
            let meta = match self.ids.get(path) {
                Some(id) => self
                    .vault
                    .read_text(*id)
                    .await
                    .ok()
                    .map(|text| parse_note(&text)),
                None => None,
            };
            self.notes.insert(path.clone(), meta);
        }
        self.notes.get(path).and_then(Option::as_ref)
    }

    pub(super) async fn resolve(&mut self, from: &VaultPath, target: &LinkTarget) -> Resolution {
        let Some(path) = self.index.resolve(from, &target.path).cloned() else {
            return Resolution::Unresolved;
        };
        let Some(id) = self.ids.get(&path).copied() else {
            return Resolution::Unresolved;
        };
        let fragment = if target.heading.is_none() && target.block.is_none() {
            Fragment::None
        } else if path.is_note() {
            match self.note(&path).await {
                Some(meta) => check_fragment(meta, target),
                None if target.heading.is_some() => Fragment::MissingHeading,
                None => Fragment::MissingBlock,
            }
        } else {
            Fragment::Ignored
        };
        Resolution::Resolved { id, path, fragment }
    }
}

impl Vault {
    /// What a link written in the note `from` points at. Embeds and Markdown links resolve
    /// by the same rules as wikilinks (see [`links`](crate::links)). A link to a heading or
    /// block also reads the target note, to say whether the heading or block exists.
    ///
    /// The path table is built from the files at the time of the call; an index that keeps
    /// one (P1-04a) uses [`LinkIndex`](super::LinkIndex) directly.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`](crate::Error::Closed); [`Error::NotFound`](crate::Error::NotFound)
    /// when `from` is not a file of the vault.
    pub async fn resolve_link(&self, from: FileId, link: &Link) -> Result<Resolution> {
        self.resolve_target(from, &link.target).await
    }

    /// As [`resolve_link`](Self::resolve_link), for a bare target: a link from a property
    /// (`PropertyLink::target`) or one the editor is still typing.
    ///
    /// # Errors
    ///
    /// As [`resolve_link`](Self::resolve_link).
    pub async fn resolve_target(&self, from: FileId, target: &LinkTarget) -> Result<Resolution> {
        let from = self.entry(from).await?.path;
        let mut resolver = Resolver::new(self).await?;
        Ok(resolver.resolve(&from, target).await)
    }

    /// Every link, embed and property link of every note, with what it resolves to: the
    /// table the fixture test checks against `expected-links.json`, and what the index
    /// (P1-04a) will keep up to date. Rows are in path order, then document order (body links
    /// and embeds as written, then property links). Notes that cannot be read as text are
    /// skipped.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`](crate::Error::Closed).
    pub async fn resolve_all_links(&self) -> Result<Vec<ResolvedLink>> {
        let mut resolver = Resolver::new(self).await?;
        let mut notes: Vec<(VaultPath, FileId)> = resolver
            .ids
            .iter()
            .filter(|(path, _)| path.is_note())
            .map(|(path, id)| (path.clone(), *id))
            .collect();
        notes.sort();
        let mut rows = Vec::new();
        for (path, id) in notes {
            let Ok(text) = self.read_text(id).await else {
                continue;
            };
            let meta = parse_note(&text);
            let mut body: Vec<(LinkOrigin, &Link)> = meta
                .links
                .iter()
                .map(|l| (LinkOrigin::Link, l))
                .chain(meta.embeds.iter().map(|l| (LinkOrigin::Embed, l)))
                .collect();
            body.sort_by_key(|(_, link)| link.span.start);
            for (origin, link) in body {
                let raw = text
                    .get(link.span.start..link.span.end)
                    .unwrap_or_default()
                    .to_owned();
                let resolution = resolver.resolve(&path, &link.target).await;
                rows.push(ResolvedLink {
                    from: path.clone(),
                    origin,
                    raw,
                    target: link.target.clone(),
                    resolution,
                });
            }
            for property in &meta.property_links {
                let alias = property
                    .alias
                    .as_ref()
                    .map_or_else(String::new, |a| format!("|{a}"));
                let raw = format!(
                    "{}: [[{}{alias}]]",
                    property.key,
                    target_text(&property.target)
                );
                let resolution = resolver.resolve(&path, &property.target).await;
                rows.push(ResolvedLink {
                    from: path.clone(),
                    origin: LinkOrigin::Property,
                    raw,
                    target: property.target.clone(),
                    resolution,
                });
            }
        }
        Ok(rows)
    }
}
