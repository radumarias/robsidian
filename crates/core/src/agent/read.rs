//! The read tools: `vault_search` and `vault_read`. They change nothing, so a second call
//! with the same key just runs again ([`ReplayClass::Read`]). Both reach the vault through
//! [`ToolScope`] only, which removes every hidden path from what they return.

use core::fmt::Write as _;

use serde::Deserialize;

use super::scope::{ToolCallKey, ToolError, ToolOutput, ToolScope};
use super::tools::{MAX_PATH_CHARS, ReplayClass, check_chars};
use crate::api::{DirListing, FileId, FileKind};
use crate::markdown::{PropertyValue, parse_note};

/// At most this many hits.
pub const MAX_SEARCH_LIMIT: u32 = 50;
/// A search query is at most this many characters.
pub const MAX_QUERY_CHARS: usize = 256;
/// A text read returns at most this many bytes of the note, cut at a line.
pub const MAX_READ_BYTES: usize = 64 * 1024;
/// A listing shows at most this many lines.
pub const MAX_TREE_LINES: usize = 300;
/// A tree goes at most this many folders down.
pub const MAX_TREE_DEPTH: u32 = 3;
/// Lists in a note's metadata are cut at this many entries.
const MAX_LIST: usize = 50;

fn default_limit() -> u32 {
    10
}

/// The arguments of [`VaultSearch`], as [`VaultSearch::SCHEMA`] describes them.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VaultSearchArgs {
    /// Words to look for. All must match, each as the start of a word; `"a phrase"` in
    /// quotes matches as written.
    pub query: String,
    /// How many hits at most.
    #[serde(default = "default_limit")]
    pub limit: u32,
}

impl VaultSearchArgs {
    /// Checks the bounds the schema states.
    ///
    /// # Errors
    ///
    /// A [`ToolError`] for an empty or long query or a limit out of range.
    pub fn validate(&self) -> Result<(), ToolError> {
        if self.query.trim().is_empty() {
            return Err(ToolError::plain("the query is empty"));
        }
        check_chars("query", &self.query, MAX_QUERY_CHARS)?;
        if !(1..=MAX_SEARCH_LIMIT).contains(&self.limit) {
            return Err(ToolError::plain(&format!(
                "limit must be from 1 to {MAX_SEARCH_LIMIT}"
            )));
        }
        Ok(())
    }
}

/// `vault_search`: full-text search over the notes' names and texts.
pub struct VaultSearch;

impl VaultSearch {
    /// The name on the wire.
    pub const NAME: &'static str = "vault_search";

    /// What the model is told the tool does.
    pub const DESCRIPTION: &'static str = "Search the notes by name and text. Every word must \
        match, each as the start of a word; put a phrase in quotes. Returns the notes' paths \
        with the text around each match. Notes under hidden folders are not searched.";

    /// JSON Schema of [`VaultSearchArgs`].
    pub const SCHEMA: &'static str = r#"{
  "type": "object",
  "properties": {
    "query": { "type": "string", "minLength": 1, "maxLength": 256, "description": "Words to find; a \"quoted phrase\" matches as written" },
    "limit": { "type": "integer", "minimum": 1, "maximum": 50, "description": "How many hits at most (default 10)" }
  },
  "required": ["query"],
  "additionalProperties": false
}"#;

    /// Reads only: run again, it gives the vault's answer now.
    pub const REPLAY: ReplayClass = ReplayClass::Read;

    /// Safe to run again.
    pub const REPLAY_SAFE: bool = true;

    /// Runs the tool. The key is not used: a read has no effect to make once.
    ///
    /// # Errors
    ///
    /// A [`ToolError`] for arguments out of bounds.
    pub async fn call(
        &self,
        scope: &ToolScope,
        _key: &ToolCallKey,
        args: VaultSearchArgs,
    ) -> Result<ToolOutput, ToolError> {
        args.validate()?;
        let hits = scope.search(&args.query, args.limit).await?;
        if hits.is_empty() {
            return Ok(ToolOutput::plain(format!(
                "No notes match \"{}\".",
                args.query.trim()
            )));
        }
        let mut out = format!(
            "{} result{} for \"{}\":",
            hits.len(),
            if hits.len() == 1 { "" } else { "s" },
            args.query.trim()
        );
        for h in &hits {
            let _ = write!(out, "\n{}: {}", h.path.as_str(), h.snippet.text);
        }
        Ok(ToolOutput::note_texts(
            hits.iter().map(|h| h.id).collect(),
            out,
        ))
    }
}

/// What `vault_read` shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReadView {
    /// The note's text.
    #[default]
    Text,
    /// The folders and files of a folder.
    Tree,
    /// A note's properties, tags, headings, links and size.
    Metadata,
}

/// The arguments of [`VaultRead`], as [`VaultRead::SCHEMA`] describes them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VaultReadArgs {
    /// A note's path (`text`, `metadata`) or a folder's (`tree`; the vault's root when
    /// left out).
    #[serde(default)]
    pub path: Option<String>,
    /// What to show.
    #[serde(default)]
    pub view: ReadView,
    /// `text` only: the line to start at, 1-based.
    #[serde(default)]
    pub from_line: Option<u32>,
    /// `tree` only: how many folders down, 1 to 3.
    #[serde(default)]
    pub depth: Option<u32>,
}

impl VaultReadArgs {
    /// Checks the bounds the schema states, and which arguments each view takes.
    ///
    /// # Errors
    ///
    /// A [`ToolError`] naming the argument.
    pub fn validate(&self) -> Result<(), ToolError> {
        if let Some(p) = &self.path {
            check_chars("path", p, MAX_PATH_CHARS)?;
        }
        match self.view {
            ReadView::Text | ReadView::Metadata
                if self.path.as_deref().is_none_or(str::is_empty) =>
            {
                return Err(ToolError::plain("path is needed to read a note"));
            }
            _ => {}
        }
        if self.from_line.is_some() && self.view != ReadView::Text {
            return Err(ToolError::plain("from_line is for the text view"));
        }
        if self.from_line == Some(0) {
            return Err(ToolError::plain("from_line starts at 1"));
        }
        if self.depth.is_some() && self.view != ReadView::Tree {
            return Err(ToolError::plain("depth is for the tree view"));
        }
        if self
            .depth
            .is_some_and(|d| !(1..=MAX_TREE_DEPTH).contains(&d))
        {
            return Err(ToolError::plain(&format!(
                "depth must be from 1 to {MAX_TREE_DEPTH}"
            )));
        }
        Ok(())
    }
}

/// `vault_read`: a note's text, a folder's listing, or a note's metadata.
pub struct VaultRead;

impl VaultRead {
    /// The name on the wire.
    pub const NAME: &'static str = "vault_read";

    /// What the model is told the tool does.
    pub const DESCRIPTION: &'static str = "Read the vault. view \"text\" returns a note's \
        text exactly, after one line that says which lines it holds; a long note is cut at a \
        line, and from_line continues. view \"tree\" lists a folder's folders and files, \
        down to depth 3. view \"metadata\" gives a note's properties, tags, headings, links \
        and backlinks. Hidden folders are not shown.";

    /// JSON Schema of [`VaultReadArgs`].
    pub const SCHEMA: &'static str = r#"{
  "type": "object",
  "properties": {
    "path": { "type": "string", "maxLength": 1024, "description": "A note's path, or a folder's for the tree; the root when left out" },
    "view": { "type": "string", "enum": ["text", "tree", "metadata"], "description": "What to show (default text)" },
    "from_line": { "type": "integer", "minimum": 1, "description": "text only: the line to start at" },
    "depth": { "type": "integer", "minimum": 1, "maximum": 3, "description": "tree only: how many folders down (default 1)" }
  },
  "additionalProperties": false
}"#;

    /// Reads only: run again, it gives the vault's answer now.
    pub const REPLAY: ReplayClass = ReplayClass::Read;

    /// Safe to run again.
    pub const REPLAY_SAFE: bool = true;

    /// Runs the tool. The key is not used: a read has no effect to make once.
    ///
    /// # Errors
    ///
    /// A [`ToolError`] the model can act on: arguments out of bounds, a path out of reach,
    /// a note or folder that is not there, a note held as bytes.
    pub async fn call(
        &self,
        scope: &ToolScope,
        _key: &ToolCallKey,
        args: VaultReadArgs,
    ) -> Result<ToolOutput, ToolError> {
        args.validate()?;
        let path = args
            .path
            .as_deref()
            .filter(|p| !p.trim_matches('/').is_empty());
        match args.view {
            ReadView::Tree => tree(scope, path, args.depth.unwrap_or(1)).await,
            ReadView::Text => {
                let file = scope.note_for_path(path.unwrap_or_default()).await?;
                text(scope, file, args.from_line.unwrap_or(1)).await
            }
            ReadView::Metadata => {
                let file = scope.note_for_path(path.unwrap_or_default()).await?;
                metadata(scope, file).await
            }
        }
    }
}

/// The number of lines of a text: the line breaks, and one more when the last line has no
/// break after it. An empty text has none.
fn line_count(text: &str) -> usize {
    if text.is_empty() {
        0
    } else {
        text.matches('\n').count() + usize::from(!text.ends_with('\n'))
    }
}

/// A note's text from line `from` (1-based), at most [`MAX_READ_BYTES`], cut at a line.
async fn text(scope: &ToolScope, file: FileId, from: u32) -> Result<ToolOutput, ToolError> {
    let (path, text) = scope.read_note(file).await?;
    let total = line_count(&text);
    let from = usize::try_from(from).unwrap_or(usize::MAX);
    if total == 0 {
        return Ok(ToolOutput::note_body(
            file,
            &format!(
                "Note {}: empty. The note's text starts on the next line.",
                path.as_str()
            ),
            "",
        ));
    }
    if from > total {
        return Err(ToolError::plain(&format!(
            "the note has {total} line{}, so from_line {from} is past its end",
            if total == 1 { "" } else { "s" }
        )));
    }
    // The byte where line `from` starts.
    let start = if from == 1 {
        0
    } else {
        text.match_indices('\n')
            .nth(from - 2)
            .map_or(text.len(), |(i, _)| i + 1)
    };
    let rest = &text[start..];
    let (body, last) = if rest.len() <= MAX_READ_BYTES {
        (rest, total)
    } else {
        // Cut at the last line break within the limit; a single line longer than the limit
        // is cut at a character.
        let mut cut = MAX_READ_BYTES;
        while !rest.is_char_boundary(cut) {
            cut -= 1;
        }
        let cut = rest[..cut].rfind('\n').map_or(cut, |i| i + 1);
        let body = &rest[..cut];
        (body, from - 1 + line_count(body))
    };
    let mut header = format!("Note {}, lines {from} to {last} of {total}.", path.as_str());
    if last < total {
        let _ = write!(
            header,
            " The note goes on: call again with from_line {}.",
            last + 1
        );
    }
    header.push_str(" The note's text starts on the next line.");
    Ok(ToolOutput::note_body(file, &header, body))
}

/// One piece of work in the walk of a folder tree.
enum Walk {
    /// List this folder (`None` is the root) at this depth.
    Dir(Option<String>, u32),
    /// Show this line, from this file when it is one.
    Line(String, Option<FileId>),
}

/// One level of a folder, and below it down to `depth`: each folder, then what it holds,
/// then the files; stopped at [`MAX_TREE_LINES`].
async fn tree(scope: &ToolScope, dir: Option<&str>, depth: u32) -> Result<ToolOutput, ToolError> {
    let dir = dir.map(|d| d.trim_matches('/').to_owned());
    let mut lines: Vec<String> = Vec::new();
    let mut sources: Vec<FileId> = Vec::new();
    let mut cut = false;
    let mut stack = vec![Walk::Dir(dir.clone(), 0)];
    while let Some(work) = stack.pop() {
        if lines.len() >= MAX_TREE_LINES {
            cut = true;
            break;
        }
        match work {
            Walk::Line(line, file) => {
                lines.push(line);
                sources.extend(file);
            }
            Walk::Dir(at, level) => {
                let DirListing { folders, files } = scope.list_dir(at.as_deref()).await?;
                let indent = "  ".repeat(level as usize);
                // Pushed in reverse of the order they are shown in.
                for f in files.iter().rev() {
                    let kind = if f.kind == FileKind::Note {
                        ""
                    } else {
                        " (attachment)"
                    };
                    stack.push(Walk::Line(
                        format!("{indent}{}{kind}", f.path.file_name()),
                        Some(f.id),
                    ));
                }
                for f in folders.iter().rev() {
                    if level + 1 < depth {
                        stack.push(Walk::Dir(Some(f.as_str().to_owned()), level + 1));
                    }
                    stack.push(Walk::Line(format!("{indent}{}/", f.file_name()), None));
                }
            }
        }
    }
    cut |= stack.iter().any(|w| matches!(w, Walk::Line(..)));
    let shown = dir.as_deref().filter(|d| !d.is_empty()).unwrap_or("/");
    let mut out = format!("Folder {shown}:");
    if lines.is_empty() {
        out.push_str(" empty.");
    }
    for l in &lines {
        out.push('\n');
        out.push_str(l);
    }
    if cut {
        let _ = write!(
            out,
            "\n... the listing stops at {MAX_TREE_LINES} lines; read a folder of its own to see the rest"
        );
    }
    Ok(ToolOutput::note_texts(sources, out))
}

/// A property value as the model reads it.
fn show(value: &PropertyValue) -> String {
    match value {
        PropertyValue::Null => "(empty)".to_owned(),
        PropertyValue::Bool(b) => b.to_string(),
        PropertyValue::Integer(n) => n.to_string(),
        PropertyValue::Float(n) => n.to_string(),
        PropertyValue::String(s) => s.clone(),
        PropertyValue::List(items) => {
            let parts: Vec<String> = items.iter().map(show).collect();
            format!("[{}]", parts.join(", "))
        }
        PropertyValue::Map(map) => {
            let parts: Vec<String> = map
                .iter()
                .map(|(k, v)| format!("{k}: {}", show(v)))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

/// `2026-12-06T11:30:00Z` for a time in milliseconds since the epoch.
fn iso(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// A note's properties, tags, headings and links.
async fn metadata(scope: &ToolScope, file: FileId) -> Result<ToolOutput, ToolError> {
    let (path, text) = scope.read_note(file).await?;
    let entry = scope.entry(file).await?;
    let meta = parse_note(&text);
    let mut out = format!(
        "Note {}\nSize: {} bytes\nModified: {}\n",
        path.as_str(),
        text.len(),
        iso(entry.modified.as_millis())
    );
    if let Some(title) = &meta.title {
        let _ = writeln!(out, "Title: {title}");
    }
    if !meta.aliases.is_empty() {
        let _ = writeln!(out, "Aliases: {}", meta.aliases.join(", "));
    }
    let tags = meta.all_tags();
    if !tags.is_empty() {
        let list: Vec<String> = tags.iter().map(|t| format!("#{t}")).collect();
        let _ = writeln!(out, "Tags: {}", list.join(" "));
    }
    if let Some(fm) = &meta.frontmatter {
        if fm.error.is_some() {
            out.push_str("Properties: the note's properties block is not valid YAML\n");
        } else {
            out.push_str("Properties:\n");
            for (k, v) in &fm.properties {
                let _ = writeln!(out, "  {k}: {}", show(v));
            }
        }
    }
    let open = meta.tasks.iter().filter(|t| !t.checked).count();
    if !meta.tasks.is_empty() {
        let _ = writeln!(out, "Tasks: {open} open, {} done", meta.tasks.len() - open);
    }
    if !meta.headings.is_empty() {
        out.push_str("Headings:\n");
        for h in meta.headings.iter().take(MAX_LIST) {
            let _ = writeln!(out, "  {} {}", "#".repeat(usize::from(h.level)), h.text);
        }
        if meta.headings.len() > MAX_LIST {
            let _ = writeln!(out, "  ... and {} more", meta.headings.len() - MAX_LIST);
        }
    }
    let outgoing = scope.outgoing_links(file).await?;
    if !outgoing.is_empty() {
        out.push_str("Links from this note:\n");
        for l in outgoing.iter().take(MAX_LIST) {
            let to = l
                .to_path
                .as_ref()
                .map_or_else(|| "(no such note)".to_owned(), |p| p.as_str().to_owned());
            let _ = writeln!(out, "  {} -> {to}", l.target.path);
        }
        if outgoing.len() > MAX_LIST {
            let _ = writeln!(out, "  ... and {} more", outgoing.len() - MAX_LIST);
        }
    }
    let back = scope.backlinks(file).await?;
    if !back.is_empty() {
        let mut from: Vec<&str> = back.iter().map(|l| l.from_path.as_str()).collect();
        from.dedup();
        out.push_str("Linked from:\n");
        for p in from.iter().take(MAX_LIST) {
            let _ = writeln!(out, "  {p}");
        }
        if from.len() > MAX_LIST {
            let _ = writeln!(out, "  ... and {} more", from.len() - MAX_LIST);
        }
    }
    let header_end = out.trim_end().len();
    out.truncate(header_end);
    Ok(ToolOutput::note_text(file, out))
}

#[cfg(test)]
mod tests {
    use super::{iso, line_count};

    #[test]
    fn times_are_iso() {
        assert_eq!(iso(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso(1_796_556_600_000), "2026-12-06T11:30:00Z");
        assert_eq!(iso(951_782_400_000), "2000-02-29T00:00:00Z");
    }

    #[test]
    fn lines_are_counted_by_their_breaks() {
        assert_eq!(line_count(""), 0);
        assert_eq!(line_count("a"), 1);
        assert_eq!(line_count("a\n"), 1);
        assert_eq!(line_count("a\nb"), 2);
        assert_eq!(line_count("\n"), 1);
    }
}
