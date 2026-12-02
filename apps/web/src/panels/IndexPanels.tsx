import { useState, type ReactNode } from "react";
import type { CoreClient } from "../core/client.ts";
import type { AliasRef, FileId, FileRef, Heading, LinkRef, Mention, TagCount } from "../core/protocol.gen.ts";
import {
  buildTagTree,
  contextLine,
  groupBacklinks,
  groupMentions,
  linkLabel,
  markSegments,
  noteName,
  outlineRows,
  sortAliases,
  splitOutgoing,
  visibleTags,
  type SourceGroup,
} from "./indexModel.ts";
import { openNote } from "./reveal.ts";
import { useActiveNotePath, useIndexQuery, type QueryState } from "./useIndexQuery.ts";

/** What a panel shows while there is no data, or null when `state` has data to show. */
function Status({ state, empty }: { state: QueryState<unknown>; empty: string }): ReactNode {
  switch (state.status) {
    case "no-vault":
      return <p className="muted ix-note">Open a vault to see this.</p>;
    case "no-note":
      return <p className="muted ix-note">{empty}</p>;
    case "error":
      return (
        <p role="alert" className="ix-note ix-error">
          {state.message}
        </p>
      );
    case "loading":
      return state.data === null ? <p className="muted ix-note">Loading…</p> : null;
    case "ready":
      return null;
  }
}

const dataOf = <T,>(state: QueryState<T>): T | null => (state.status === "ready" || state.status === "loading" ? state.data : null);

function Section({ title, count, children }: { title: string; count?: number; children: ReactNode }) {
  return (
    <section className="ix-section">
      <h3 className="ix-heading">
        {title}
        {count !== undefined && <span className="ix-count">{count}</span>}
      </h3>
      {children}
    </section>
  );
}

function NoteButton({ path, at, children, testId }: { path: string; at?: number; children: ReactNode; testId?: string }) {
  return (
    <button type="button" className="ix-link" data-testid={testId} title={path} onClick={() => openNote(path, at)}>
      {children}
    </button>
  );
}

// ---- Backlinks ----

interface LinkItem {
  link: LinkRef;
  context: string;
}

interface BacklinkData {
  groups: SourceGroup<LinkItem>[];
  total: number;
}

/** The text of every note in `ids`, read once each (at most `limit`, the rest answer null). */
async function readTexts(client: CoreClient, notes: { id: FileId }[], limit = 100): Promise<Map<FileId, string>> {
  const out = new Map<FileId, string>();
  await Promise.all(
    notes.slice(0, limit).map(async ({ id }) => {
      try {
        out.set(id, (await client.request<"readText">({ type: "readText", id })).value);
      } catch {
        // A note that went since the query: it shows without a context line.
      }
    }),
  );
  return out;
}

function linkContext(link: LinkRef, text: string | undefined): string {
  if (link.span && text !== undefined) return contextLine(text, link.span.start).text;
  if (link.property) return `${link.property}: [[${linkLabel(link)}]]`;
  return `[[${linkLabel(link)}]]`;
}

export function BacklinksPanel() {
  const state = useIndexQuery<BacklinkData>(
    async ({ client, id }) => {
      const links = await client.backlinks(id as FileId);
      const groups = groupBacklinks(links);
      const texts = await readTexts(client, groups);
      return {
        total: links.length,
        groups: groups.map((g) => ({ ...g, items: g.items.map((link) => ({ link, context: linkContext(link, texts.get(g.id)) })) })),
      };
    },
    { needsNote: true },
  );
  const [showMentions, setShowMentions] = useState(false);
  const data = dataOf(state);
  return (
    <div className="ix-panel" data-testid="panel-backlinks">
      <Status state={state} empty="Open a note to see what links to it." />
      {data && (
        <Section title="Linked mentions" count={data.total}>
          {data.groups.length === 0 ? (
            <p className="muted ix-note">No backlinks.</p>
          ) : (
            <ul className="ix-groups" aria-label="Backlinks">
              {data.groups.map((g) => (
                <li key={g.id} className="ix-group" data-path={g.path}>
                  <NoteButton path={g.path}>{noteName(g.path)}</NoteButton>
                  <span className="ix-count">{g.items.length}</span>
                  <ul className="ix-items">
                    {g.items.map(({ link, context }, i) => (
                      <li key={i}>
                        <button
                          type="button"
                          className="ix-context"
                          data-testid="backlink"
                          data-from={g.path}
                          data-origin={link.origin}
                          onClick={() => openNote(g.path, link.span?.start)}
                        >
                          {context}
                        </button>
                      </li>
                    ))}
                  </ul>
                </li>
              ))}
            </ul>
          )}
        </Section>
      )}
      {state.status !== "no-vault" && state.status !== "no-note" && (
        <div className="ix-section">
          <button type="button" className="ix-toggle" aria-expanded={showMentions} onClick={() => setShowMentions(!showMentions)}>
            {showMentions ? "▾" : "▸"} Unlinked mentions
          </button>
          {showMentions && <UnlinkedMentions />}
        </div>
      )}
    </div>
  );
}

function UnlinkedMentions() {
  const state = useIndexQuery<Mention[]>(({ client, id }) => client.unlinkedMentions(id as FileId), { needsNote: true });
  const data = dataOf(state);
  const groups = data ? groupMentions(data) : [];
  return (
    <div data-testid="unlinked-mentions">
      <Status state={state} empty="" />
      {data && groups.length === 0 && <p className="muted ix-note">No unlinked mentions.</p>}
      <ul className="ix-groups" aria-label="Unlinked mentions">
        {groups.map((g) => (
          <li key={g.id} className="ix-group" data-path={g.path}>
            <NoteButton path={g.path}>{noteName(g.path)}</NoteButton>
            <span className="ix-count">{g.items.length}</span>
            <ul className="ix-items">
              {g.items.map((m, i) => (
                <li key={i}>
                  <button type="button" className="ix-context" data-testid="mention" data-in={g.path} data-name={m.name} onClick={() => openNote(g.path, m.span.start)}>
                    {markSegments(m.context).map((s, j) => (s.marked ? <mark key={j}>{s.text}</mark> : <span key={j}>{s.text}</span>))}
                  </button>
                </li>
              ))}
            </ul>
          </li>
        ))}
      </ul>
    </div>
  );
}

// ---- Outgoing links ----

export function OutgoingLinksPanel() {
  const state = useIndexQuery<LinkRef[]>(({ client, id }) => client.outgoingLinks(id as FileId), { needsNote: true });
  const data = dataOf(state);
  const parts = data ? splitOutgoing(data) : null;
  const row = (l: LinkRef, i: number) => (
    <li key={i}>
      {l.to !== null && l.toPath !== null ? (
        <NoteButton path={l.toPath} testId="outgoing-link">
          {linkLabel(l)}
          {l.origin !== "link" && <span className="ix-badge">{l.origin}</span>}
        </NoteButton>
      ) : (
        <button
          type="button"
          className="ix-link ix-unresolved"
          data-testid="unresolved-link"
          title="No note has this name"
          onClick={() => l.span && openNote(l.fromPath, l.span.start)}
        >
          {linkLabel(l)}
        </button>
      )}
    </li>
  );
  return (
    <div className="ix-panel" data-testid="panel-outgoing">
      <Status state={state} empty="Open a note to see its links." />
      {parts && (
        <>
          <Section title="Links" count={parts.resolved.length}>
            {parts.resolved.length === 0 ? <p className="muted ix-note">No links.</p> : <ul className="ix-plain" aria-label="Outgoing links">{parts.resolved.map(row)}</ul>}
          </Section>
          <Section title="Unresolved links" count={parts.unresolved.length}>
            {parts.unresolved.length === 0 ? <p className="muted ix-note">None.</p> : <ul className="ix-plain" aria-label="Unresolved links">{parts.unresolved.map(row)}</ul>}
          </Section>
        </>
      )}
    </div>
  );
}

// ---- Tags ----

export function TagsPanel() {
  const tags = useIndexQuery<TagCount[]>(({ client }) => client.tags(), { needsNote: false });
  const [collapsed, setCollapsed] = useState<ReadonlySet<string>>(new Set());
  const [selected, setSelected] = useState<string | null>(null);
  const files = useIndexQuery<FileRef[]>(({ client }) => client.filesWithTag(selected as string), { needsNote: false, enabled: selected !== null }, [selected]);
  const data = dataOf(tags);
  const tree = data ? buildTagTree(data) : [];
  const toggle = (name: string) =>
    setCollapsed((c) => {
      const next = new Set(c);
      if (!next.delete(name)) next.add(name);
      return next;
    });
  const list = dataOf(files);
  return (
    <div className="ix-panel" data-testid="panel-tags">
      <Status state={tags} empty="" />
      {data && tree.length === 0 && <p className="muted ix-note">No tags in this vault.</p>}
      <ul className="ix-tags" role="tree" aria-label="Tags">
        {visibleTags(tree, collapsed).map(({ node, depth }) => (
          <li
            key={node.name}
            role="treeitem"
            aria-selected={selected === node.name}
            aria-expanded={node.children.length > 0 ? !collapsed.has(node.name) : undefined}
            aria-level={depth + 1}
            data-tag={node.name}
            className={`ix-tag${selected === node.name ? " ix-tag-on" : ""}`}
            style={{ paddingLeft: depth * 14 }}
          >
            {node.children.length > 0 ? (
              <button type="button" className="icon-btn" aria-label={`${collapsed.has(node.name) ? "Expand" : "Collapse"} ${node.name}`} onClick={() => toggle(node.name)}>
                {collapsed.has(node.name) ? "▸" : "▾"}
              </button>
            ) : (
              <span className="ix-tag-gap" aria-hidden="true" />
            )}
            <button type="button" className="ix-link ix-tag-name" onClick={() => setSelected(selected === node.name ? null : node.name)}>
              #{node.segment}
            </button>
            <span className="ix-count" title={`${node.notes} notes`}>
              {node.count}
            </span>
          </li>
        ))}
      </ul>
      {selected !== null && (
        <Section title={`Notes tagged #${selected}`} count={list?.length}>
          <Status state={files} empty="" />
          <ul className="ix-plain" aria-label={`Notes tagged ${selected}`}>
            {(list ?? []).map((f) => (
              <li key={f.id}>
                <NoteButton path={f.path} testId="tagged-file">
                  {f.path}
                </NoteButton>
              </li>
            ))}
          </ul>
        </Section>
      )}
    </div>
  );
}

// ---- Aliases ----

interface AliasData {
  mine: AliasRef[];
  all: AliasRef[];
}

export function AliasesPanel() {
  const state = useIndexQuery<AliasData>(
    async ({ client, id }) => {
      const [mine, all] = await Promise.all([id === null ? Promise.resolve([]) : client.aliases(id), client.aliases(null)]);
      return { mine, all: sortAliases(all) };
    },
    { needsNote: false, withNote: true },
  );
  const path = useActiveNotePath();
  const data = dataOf(state);
  return (
    <div className="ix-panel" data-testid="panel-aliases">
      <Status state={state} empty="" />
      {data && (
        <>
          <Section title="This note" count={data.mine.length}>
            {data.mine.length === 0 ? (
              <p className="muted ix-note">{path ? "No aliases." : "Open a note to see its aliases."}</p>
            ) : (
              <ul className="ix-plain" aria-label="Aliases of this note">
                {data.mine.map((a) => (
                  <li key={a.alias} data-testid="note-alias">
                    {a.alias}
                  </li>
                ))}
              </ul>
            )}
          </Section>
          <Section title="Every alias" count={data.all.length}>
            <ul className="ix-plain" aria-label="Aliases in the vault">
              {data.all.map((a, i) => (
                <li key={i} className="ix-alias">
                  <NoteButton path={a.path} testId="vault-alias">
                    {a.alias}
                  </NoteButton>
                  <span className="muted ix-where">{noteName(a.path)}</span>
                </li>
              ))}
            </ul>
          </Section>
        </>
      )}
    </div>
  );
}

// ---- Outline ----

export function OutlinePanel() {
  const state = useIndexQuery<Heading[]>(({ client, id }) => client.outline(id as FileId), { needsNote: true });
  const path = useActiveNotePath();
  const data = dataOf(state);
  return (
    <div className="ix-panel" data-testid="panel-outline">
      <Status state={state} empty="Open a note to see its headings." />
      {data && data.length === 0 && <p className="muted ix-note">No headings.</p>}
      {data && path && (
        <ul className="ix-plain" aria-label="Outline">
          {outlineRows(data).map(({ heading, depth }, i) => (
            <li key={i} style={{ paddingLeft: depth * 14 }}>
              <button type="button" className="ix-link" data-testid="heading" data-level={heading.level} onClick={() => openNote(path, heading.span.start)}>
                {heading.text}
              </button>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
