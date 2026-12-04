//! The public index queries (row P1-04b, docs/design/index.md, "Queries").
//!
//! Each one waits for the vault to be `Ready` (the first index build), then reads the
//! index on `Env::spawn_blocking`. A query about one note takes its id; an id that was
//! merged into another answers for the keeper, and one that is not visible is
//! [`Error::NotFound`](crate::Error::NotFound).

use super::Vault;
use crate::api::{
    AliasRef, FileId, FileRef, GraphOptions, Heading, LinkRef, Mention, SearchHit, TagCount,
    TaskRef, VaultGraph,
};
use crate::error::Result;
use crate::index::{graph, query};
use crate::query::{QueryReply, QueryRequest};

impl Vault {
    /// The links, embeds and property links in other notes that resolve to this file, in
    /// path order and, within a note, document order (property links last). A link of a
    /// note to itself is not a backlink.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`](crate::Error::Closed); [`Error::NotFound`](crate::Error::NotFound).
    pub async fn backlinks(&self, id: FileId) -> Result<Vec<LinkRef>> {
        let id = self.entry(id).await?.id;
        self.query_index(move |c| query::backlinks(c, id)).await
    }

    /// Every link, embed and property link of a note, resolved or not, in document order
    /// (property links last). A link into the note itself (`[[#Heading]]`) resolves to it.
    ///
    /// # Errors
    ///
    /// As [`backlinks`](Self::backlinks).
    pub async fn outgoing_links(&self, id: FileId) -> Result<Vec<LinkRef>> {
        let id = self.entry(id).await?.id;
        self.query_index(move |c| query::outgoing_links(c, id))
            .await
    }

    /// The links that resolve to no file, of one note or, with `None`, of the whole vault
    /// (in path order). A link to a missing heading of a file that exists is resolved.
    ///
    /// # Errors
    ///
    /// As [`backlinks`](Self::backlinks), when an id is given.
    pub async fn unresolved_links(&self, id: Option<FileId>) -> Result<Vec<LinkRef>> {
        let id = self.keeper(id).await?;
        self.query_index(move |c| query::unresolved_links(c, id))
            .await
    }

    /// Where other notes write this note's name or an alias as plain text, outside links,
    /// tags and properties: Obsidian's unlinked mentions. In path and document order.
    ///
    /// # Errors
    ///
    /// As [`backlinks`](Self::backlinks).
    pub async fn unlinked_mentions(&self, id: FileId) -> Result<Vec<Mention>> {
        let id = self.entry(id).await?.id;
        self.query_index(move |c| query::unlinked_mentions(c, id))
            .await
    }

    /// Every tag of the vault, in name order, with its count. Tags compare without case,
    /// and a nested tag `a/b` counts under `a` as well.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`](crate::Error::Closed).
    pub async fn tags(&self) -> Result<Vec<TagCount>> {
        self.query_index(query::tags).await
    }

    /// The notes that use `tag` (with or without `#`) or a tag nested under it, in path
    /// order.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`](crate::Error::Closed).
    pub async fn files_with_tag(&self, tag: String) -> Result<Vec<FileRef>> {
        self.query_index(move |c| query::files_with_tag(c, &tag))
            .await
    }

    /// The aliases of one note or, with `None`, of every note, in alias order.
    ///
    /// # Errors
    ///
    /// As [`backlinks`](Self::backlinks), when an id is given.
    pub async fn aliases(&self, id: Option<FileId>) -> Result<Vec<AliasRef>> {
        let id = self.keeper(id).await?;
        self.query_index(move |c| query::aliases(c, id)).await
    }

    /// A note's headings in document order: the outline.
    ///
    /// # Errors
    ///
    /// As [`backlinks`](Self::backlinks).
    pub async fn outline(&self, id: FileId) -> Result<Vec<Heading>> {
        let id = self.entry(id).await?.id;
        self.query_index(move |c| query::outline(c, id)).await
    }

    /// The tasks of one note or, with `None`, of every note, in path and document order.
    ///
    /// # Errors
    ///
    /// As [`backlinks`](Self::backlinks), when an id is given.
    pub async fn tasks(&self, id: Option<FileId>) -> Result<Vec<TaskRef>> {
        let id = self.keeper(id).await?;
        self.query_index(move |c| query::tasks(c, id)).await
    }

    /// Full-text search over the notes' names and texts: at most `limit` hits (500 at
    /// most), best first.
    ///
    /// Words are separated by spaces and all must match, each as the start of a word; a
    /// `"quoted phrase"` matches as written. Case and diacritics do not matter, and text
    /// in scripts written without spaces matches as a substring. A query with no word in
    /// it finds nothing. It is [`query`](Self::query) with case ignored and the best match
    /// first, so the operators work too; a query that does not parse finds nothing.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`](crate::Error::Closed).
    pub async fn search(&self, query: String, limit: u32) -> Result<Vec<SearchHit>> {
        self.query_index(move |c| query::search(c, &query, limit))
            .await
    }

    /// Runs a query of the search language (Obsidian's operators, row P5-01c,
    /// `docs/design/query-language.md`): the hits in the order asked for, or the errors of
    /// a query that does not parse or uses what does not run yet. Deterministic: the same
    /// query on the same index gives the same answer, cut at the same place when it reads
    /// more text than a query may.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`](crate::Error::Closed). A bad query is not an error.
    pub async fn query(&self, request: QueryRequest) -> Result<QueryReply> {
        self.query_index(move |c| crate::query::exec::run(c, &request))
            .await
    }

    /// The vault as a graph: its files and the links between them, shaped by `options`
    /// (row P5-06). Deterministic: nodes in path order, then unresolved targets by name,
    /// edges by `(source, target)`.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`](crate::Error::Closed).
    pub async fn graph(&self, options: GraphOptions) -> Result<VaultGraph> {
        self.query_index(move |c| graph::graph(c, &options)).await
    }

    /// The id a query asks about, as its keeper.
    async fn keeper(&self, id: Option<FileId>) -> Result<Option<FileId>> {
        match id {
            Some(id) => Ok(Some(self.entry(id).await?.id)),
            None => Ok(None),
        }
    }
}
