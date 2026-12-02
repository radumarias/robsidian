import type { ReactNode } from "react";
import type { Link, LinkTarget, NoteMetadata, PropertyValue, Span } from "../core/protocol.gen.ts";

function formatTarget(t: LinkTarget): string {
  return `${t.path}${t.heading !== null ? `#${t.heading}` : ""}${t.block !== null ? `#^${t.block}` : ""}`;
}

function Where({ span }: { span: Span }) {
  return (
    <span className="meta-where" title={`UTF-16 units ${span.start} to ${span.end}`}>
      line {span.line}
    </span>
  );
}

function PropertyValueView({ value }: { value: PropertyValue }): ReactNode {
  if (value === null) return <span className="muted">empty</span>;
  if (Array.isArray(value)) {
    return (
      <span className="chips">
        {value.map((v, i) => (
          <span className="chip" key={i}>
            <PropertyValueView value={v} />
          </span>
        ))}
      </span>
    );
  }
  if (typeof value === "object") {
    return (
      <dl className="meta-props meta-props-nested">
        {Object.entries(value).map(([k, v]) => (
          <div key={k}>
            <dt>{k}</dt>
            <dd>
              <PropertyValueView value={v} />
            </dd>
          </div>
        ))}
      </dl>
    );
  }
  return <>{String(value)}</>;
}

function Section({ id, title, count, children }: { id: string; title: string; count: number; children: ReactNode }) {
  if (count === 0) return null;
  return (
    <section className="meta-section" aria-labelledby={`meta-${id}`} data-testid={`meta-${id}`}>
      <h3 id={`meta-${id}`}>
        {title} <span className="meta-count">{count}</span>
      </h3>
      {children}
    </section>
  );
}

function LinkList({ links }: { links: Link[] }) {
  return (
    <ul className="meta-list">
      {links.map((l, i) => (
        <li key={i}>
          <code>{formatTarget(l.target)}</code>
          {l.alias !== null && <span className="muted"> as “{l.alias}”</span>} <span className="meta-kind">{l.kind}</span>{" "}
          <Where span={l.span} />
        </li>
      ))}
    </ul>
  );
}

/** What the core read from a note, in sections that are left out when empty. */
export function NoteMetadataView({ meta }: { meta: NoteMetadata }) {
  const props = meta.frontmatter ? Object.entries(meta.frontmatter.properties) : [];
  // Properties first, then the text, each tag once.
  const tags = [...new Set([...meta.frontmatterTags, ...meta.tags.map((t) => t.name)])];
  const empty =
    !meta.frontmatter &&
    tags.length + meta.links.length + meta.embeds.length + meta.headings.length + meta.tasks.length + meta.callouts.length === 0;
  return (
    <div className="meta" data-testid="metadata">
      {empty && <p className="muted">Nothing found: no properties, tags, links, headings, tasks or callouts.</p>}
      {meta.frontmatter?.error != null && (
        <p role="alert" className="meta-error">
          Properties could not be read: {meta.frontmatter.error}
        </p>
      )}
      <Section id="properties" title="Properties" count={props.length}>
        <dl className="meta-props">
          {props.map(([k, v]) => (
            <div key={k}>
              <dt>{k}</dt>
              <dd>
                <PropertyValueView value={v} />
              </dd>
            </div>
          ))}
        </dl>
      </Section>
      <Section id="aliases" title="Aliases" count={meta.aliases.length}>
        <span className="chips">
          {meta.aliases.map((a) => (
            <span className="chip" key={a}>
              {a}
            </span>
          ))}
        </span>
      </Section>
      <Section id="tags" title="Tags" count={tags.length}>
        <span className="chips">
          {tags.map((t) => (
            <span className="chip chip-tag" key={t}>
              #{t}
            </span>
          ))}
        </span>
      </Section>
      <Section id="links" title="Links" count={meta.links.length}>
        <LinkList links={meta.links} />
      </Section>
      <Section id="embeds" title="Embeds" count={meta.embeds.length}>
        <LinkList links={meta.embeds} />
      </Section>
      <Section id="property-links" title="Links in properties" count={meta.propertyLinks.length}>
        <ul className="meta-list">
          {meta.propertyLinks.map((l, i) => (
            <li key={i}>
              <code>{formatTarget(l.target)}</code> <span className="muted">in {l.key}</span>
            </li>
          ))}
        </ul>
      </Section>
      <Section id="headings" title="Headings" count={meta.headings.length}>
        <ul className="meta-list">
          {meta.headings.map((h, i) => (
            <li key={i} style={{ paddingLeft: `${(h.level - 1) * 14}px` }}>
              <span className="meta-kind">h{h.level}</span> {h.text} <Where span={h.span} />
            </li>
          ))}
        </ul>
      </Section>
      <Section id="tasks" title="Tasks" count={meta.tasks.length}>
        <ul className="meta-list">
          {meta.tasks.map((t, i) => (
            <li key={i} style={{ paddingLeft: `${t.depth * 14}px` }}>
              <span aria-hidden="true">{t.checked ? "☑" : "☐"}</span>
              <span className="sr-only">{t.checked ? "done" : "open"}</span> {t.text}
              {t.status !== " " && t.status !== "x" && <span className="meta-kind"> [{t.status}]</span>}
            </li>
          ))}
        </ul>
      </Section>
      <Section id="callouts" title="Callouts" count={meta.callouts.length}>
        <ul className="meta-list">
          {meta.callouts.map((c, i) => (
            <li key={i}>
              <span className="meta-kind">{c.kind}</span>
              {c.fold !== null && <span className="muted"> ({c.fold})</span>}
              {c.title !== null && <> {c.title}</>} <Where span={c.span} />
            </li>
          ))}
        </ul>
      </Section>
      <Section id="block-ids" title="Block ids" count={meta.blockIds.length}>
        <span className="chips">
          {meta.blockIds.map((b) => (
            <span className="chip" key={b.id}>
              ^{b.id}
            </span>
          ))}
        </span>
      </Section>
    </div>
  );
}
