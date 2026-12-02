//! Focused tests for the rules the fixture snapshots only show in passing.

use super::link::{is_external, parse_destination, parse_wikilink, percent_decode};
use super::tags::is_valid_tag;
use super::*;

fn tag_names(src: &str) -> Vec<String> {
    parse_note(src).tags.into_iter().map(|t| t.name).collect()
}

fn slice<'a>(src: &'a str, span: &Span) -> &'a str {
    &src[span.start..span.end]
}

// ---- tags ----------------------------------------------------------------------------

#[test]
fn tags_follow_obsidian_rules() {
    assert_eq!(tag_names("#a #b/c #d_e #f-g"), ["a", "b/c", "d_e", "f-g"]);
    assert_eq!(tag_names("#1984 #2026/12 #123"), Vec::<String>::new());
    assert_eq!(
        tag_names("#y1984 #1984y #v2 #1/a"),
        ["y1984", "1984y", "v2", "1/a"]
    );
    assert_eq!(tag_names("# heading space and a # b"), Vec::<String>::new());
}

#[test]
fn tags_do_not_start_inside_words_paths_or_escapes() {
    assert_eq!(
        tag_names("a#b C# https://x.org/p#frag &#35; \\#esc"),
        Vec::<String>::new()
    );
    assert_eq!(
        tag_names("(#paren) \"#quoted\" [#bracket] x,#comma"),
        ["paren", "quoted", "bracket", "comma"]
    );
}

#[test]
fn tags_stop_at_punctuation_and_drop_trailing_slash() {
    assert_eq!(
        tag_names("#one, #two. #three! #four/ #five/six/"),
        ["one", "two", "three", "four", "five/six"]
    );
}

#[test]
fn tags_allow_unicode_and_emoji() {
    assert_eq!(
        tag_names("#日本語 #naïve #идея #🚀 #ok-🎉"),
        ["日本語", "naïve", "идея", "🚀", "ok-🎉"]
    );
}

#[test]
fn tags_in_code_html_math_comments_and_link_destinations_do_not_count() {
    let src = "`#a` ``#b`` <span>x</span> $#c$ %%#d%% [x](n.md#e) <https://x.org/#f>\n\
               ```\n#g\n```\n\n    #h\n\n<div>#i</div>\n\n%%\n#j\n%%\n\nreal #k";
    assert_eq!(tag_names(src), ["k"]);
}

#[test]
fn tag_span_slices_to_the_tag() {
    let src = "word #nested/tag, more";
    let meta = parse_note(src);
    assert_eq!(slice(src, &meta.tags[0].span), "#nested/tag");
}

#[test]
fn tags_work_in_headings_lists_tables_quotes_and_tasks() {
    let src = "# H #h\n\n- l #l\n- [ ] t #t\n\n> q #q\n\n| a |\n|---|\n| #c |\n";
    assert_eq!(tag_names(src), ["h", "l", "t", "q", "c"]);
}

#[test]
fn tag_validity() {
    for ok in ["a", "a/b", "y1984", "1984y", "a_b", "a-b", "🚀"] {
        assert!(is_valid_tag(ok), "{ok}");
    }
    for bad in ["", "1984", "12/34", "a b", "a/", "a.b", "a#b"] {
        assert!(!is_valid_tag(bad), "{bad}");
    }
}

// ---- links ---------------------------------------------------------------------------

#[test]
fn wikilink_forms() {
    let t = |s| parse_wikilink(s).expect(s);
    assert_eq!(
        t("a").0,
        LinkTarget {
            path: "a".into(),
            heading: None,
            block: None
        }
    );
    assert_eq!(t("a|b").1.as_deref(), Some("b"));
    assert_eq!(t("a|b|c").1.as_deref(), Some("b|c"));
    assert_eq!(t("a\\|b").0.path, "a");
    assert_eq!(t("a\\|b").1.as_deref(), Some("b"));
    assert_eq!(t("a#h").0.heading.as_deref(), Some("h"));
    assert_eq!(t("a#h1#h2").0.heading.as_deref(), Some("h1#h2"));
    assert_eq!(t("a#^blk").0.block.as_deref(), Some("blk"));
    assert_eq!(t("#h").0.path, "");
    assert_eq!(t("#^blk").0.block.as_deref(), Some("blk"));
    assert_eq!(t("  spaced  ").0.path, "spaced");
    assert_eq!(t("a|").1, None);
    assert_eq!(t("a#").0.heading, None);
    assert!(parse_wikilink("").is_none());
    assert!(parse_wikilink("   ").is_none());
    assert!(parse_wikilink("|alias").is_none());
    assert!(parse_wikilink("#").is_none());
}

#[test]
fn links_and_embeds_are_told_apart() {
    let src = "[[a]] ![[b.png|50]] [c](c.md) ![d](d.png)";
    let meta = parse_note(src);
    let paths = |v: &[Link]| v.iter().map(|l| l.target.path.clone()).collect::<Vec<_>>();
    assert_eq!(paths(&meta.links), ["a", "c.md"]);
    assert_eq!(paths(&meta.embeds), ["b.png", "d.png"]);
    assert_eq!(meta.embeds[0].alias.as_deref(), Some("50"));
    assert_eq!(slice(src, &meta.embeds[0].span), "![[b.png|50]]");
    assert_eq!(slice(src, &meta.links[1].span), "[c](c.md)");
}

#[test]
fn links_in_code_comments_and_html_do_not_count() {
    let src = "`[[a]]` %%[[b]]%% <i>[[c]]</i>\n\n<div>[[html]]</div>\n\n```\n[[d]]\n```\n\n    [[e]]\n\n[[real]]";
    let meta = parse_note(src);
    let paths: Vec<_> = meta.links.iter().map(|l| l.target.path.as_str()).collect();
    // Text between inline HTML tags is still prose; only the tags themselves are skipped.
    assert_eq!(paths, ["c", "real"]);
}

#[test]
fn escaped_and_multiline_wikilinks_are_not_links() {
    let meta = parse_note("\\[\\[esc]] [[two\nlines]] [[ ]] [[]]");
    assert_eq!(meta.links, []);
}

#[test]
fn markdown_links_skip_external_destinations() {
    let src = "[a](https://x.org) [b](mailto:a@b.c) [c](//cdn.x/y) [d](obsidian://open) [e](e.md)";
    let meta = parse_note(src);
    assert_eq!(meta.links.len(), 1);
    assert_eq!(meta.links[0].target.path, "e.md");
}

#[test]
fn markdown_destinations_are_decoded_and_split() {
    let t = parse_destination("My%20Note.md#Some%20Heading").unwrap();
    assert_eq!(t.path, "My Note.md");
    assert_eq!(t.heading.as_deref(), Some("Some Heading"));
    assert_eq!(
        parse_destination("n.md#^blk").unwrap().block.as_deref(),
        Some("blk")
    );
    assert_eq!(parse_destination("#h").unwrap().path, "");
    assert!(parse_destination("").is_none());
    assert!(parse_destination("https://x.org").is_none());
}

#[test]
fn external_detection() {
    for url in [
        "http://a",
        "https://a",
        "mailto:a@b",
        "obsidian://x",
        "//host/p",
        "tel:1",
        "ftp://x",
    ] {
        assert!(is_external(url), "{url}");
    }
    for url in [
        "a.md", "dir/a.md", "./a.md", "../a.md", "#h", "C:\\x.md", "a:b c",
    ] {
        assert!(!is_external(url) || url == "a:b c", "{url}");
    }
}

#[test]
fn percent_decoding() {
    assert_eq!(percent_decode("a%20b%2Fc"), "a b/c");
    assert_eq!(percent_decode("%E6%97%A5"), "日");
    assert_eq!(percent_decode("100%"), "100%");
    assert_eq!(percent_decode("%zz"), "%zz");
    assert_eq!(percent_decode("%FF"), "%FF");
}

#[test]
fn links_inside_string_properties_are_collected() {
    let meta =
        parse_note("---\nup: \"[[Parent|P]]\"\nl: [\"[[A]]\", \"x [[B#h]] y\"]\nn: 3\n---\n");
    let found: Vec<_> = meta
        .property_links
        .iter()
        .map(|l| (l.key.as_str(), l.target.path.as_str()))
        .collect();
    assert_eq!(found, [("up", "Parent"), ("l", "A"), ("l", "B")]);
    assert_eq!(meta.property_links[0].alias.as_deref(), Some("P"));
    assert!(
        meta.links.is_empty(),
        "property links stay out of body links"
    );
}

// ---- frontmatter ----------------------------------------------------------------------

#[test]
fn no_frontmatter() {
    let meta = parse_note("# Just a note\n");
    assert!(meta.frontmatter.is_none());
    assert_eq!(meta.headings.len(), 1);
}

#[test]
fn frontmatter_must_start_on_the_first_line() {
    for src in [
        "\n---\na: 1\n---\n",
        " ---\na: 1\n---\n",
        "text\n---\na: 1\n---\n",
    ] {
        assert!(parse_note(src).frontmatter.is_none(), "{src:?}");
    }
}

#[test]
fn unclosed_frontmatter_is_not_frontmatter() {
    let meta = parse_note("---\na: 1\n\n# Heading\n");
    assert!(meta.frontmatter.is_none());
}

#[test]
fn frontmatter_can_close_with_three_dots_and_trailing_spaces() {
    let src = "---  \na: 1\n...  \nbody #t\n";
    let meta = parse_note(src);
    let fm = meta.frontmatter.expect("frontmatter");
    assert_eq!(fm.properties["a"], PropertyValue::Integer(1));
    assert_eq!(slice(src, &fm.span), "---  \na: 1\n...");
    assert_eq!(meta.tags.len(), 1);
    assert_eq!(meta.tags[0].span.line, 4);
}

#[test]
fn empty_frontmatter_is_an_empty_map() {
    let fm = parse_note("---\n---\ntext")
        .frontmatter
        .expect("frontmatter");
    assert!(fm.properties.is_empty());
    assert!(fm.error.is_none());
}

#[test]
fn frontmatter_at_end_of_file_without_newline() {
    let fm = parse_note("---\na: 1\n---")
        .frontmatter
        .expect("frontmatter");
    assert_eq!(fm.properties.len(), 1);
}

#[test]
fn invalid_yaml_is_reported_and_the_body_still_parses() {
    let meta = parse_note("---\na: [unclosed\n---\n# Body #tag [[x]]\n");
    let fm = meta.frontmatter.expect("frontmatter");
    assert!(fm.error.is_some());
    assert!(fm.properties.is_empty());
    assert_eq!(meta.tags.len(), 1);
    assert_eq!(meta.links.len(), 1);
}

#[test]
fn non_mapping_yaml_is_an_error() {
    let fm = parse_note("---\n- a\n- b\n---\n")
        .frontmatter
        .expect("frontmatter");
    assert!(fm.error.is_some());
    let fm = parse_note("---\njust text\n---\n")
        .frontmatter
        .expect("frontmatter");
    assert!(fm.error.is_some());
}

#[test]
fn property_order_and_types_are_kept() {
    let meta = parse_note(
        "---\nz: 1\na: 2.5\nm: true\nn:\ns: text\nd: 2026-12-01\nl: [1, a]\no: {k: v}\n---\n",
    );
    let props = meta.frontmatter.expect("frontmatter").properties;
    let keys: Vec<_> = props.keys().map(String::as_str).collect();
    assert_eq!(keys, ["z", "a", "m", "n", "s", "d", "l", "o"]);
    assert_eq!(props["z"], PropertyValue::Integer(1));
    assert_eq!(props["a"], PropertyValue::Float(2.5));
    assert_eq!(props["m"], PropertyValue::Bool(true));
    assert_eq!(props["n"], PropertyValue::Null);
    assert_eq!(props["s"], PropertyValue::String("text".into()));
    assert_eq!(props["d"], PropertyValue::String("2026-12-01".into()));
    assert_eq!(
        props["l"],
        PropertyValue::List(vec![
            PropertyValue::Integer(1),
            PropertyValue::String("a".into())
        ])
    );
    assert!(matches!(props["o"], PropertyValue::Map(_)));
}

#[test]
fn title_aliases_and_tags_from_properties() {
    let meta = parse_note(
        "---\ntitle: T\naliases: [A, B]\ntags: [x, \"#y\", 2024, z/w, \"bad tag\", x]\n---\n",
    );
    assert_eq!(meta.title.as_deref(), Some("T"));
    assert_eq!(meta.aliases, ["A", "B"]);
    assert_eq!(meta.frontmatter_tags, ["x", "y", "z/w"]);

    let meta = parse_note("---\nalias: One\ntag: solo\n---\n");
    assert_eq!(meta.aliases, ["One"]);
    assert_eq!(meta.frontmatter_tags, ["solo"]);

    let meta = parse_note("---\naliases: a, b\ntags: \"#p, q r\"\n---\n");
    assert_eq!(meta.aliases, ["a", "b"]);
    assert_eq!(meta.frontmatter_tags, ["p", "q", "r"]);

    let meta = parse_note("---\ntitle: 5\naliases:\ntags: []\n---\n");
    assert_eq!(meta.title, None);
    assert_eq!(meta.aliases, Vec::<String>::new());
    assert_eq!(meta.frontmatter_tags, Vec::<String>::new());
}

#[test]
fn all_tags_merges_without_duplicates() {
    let meta = parse_note("---\ntags: [a, b]\n---\n#b #c #c\n");
    assert_eq!(meta.all_tags(), ["a", "b", "c"]);
}

// ---- headings, block ids, callouts, tasks ---------------------------------------------

#[test]
fn headings_have_plain_text_and_positions() {
    let src = "# One *two* `three` [[four|five]] #six\n\nSetext\n===\n\n###### Deep ##\n";
    let meta = parse_note(src);
    let got: Vec<_> = meta
        .headings
        .iter()
        .map(|h| (h.level, h.text.as_str()))
        .collect();
    assert_eq!(
        got,
        [(1, "One two three five #six"), (1, "Setext"), (6, "Deep")]
    );
    assert_eq!(meta.headings[0].span.line, 1);
    assert_eq!(meta.headings[1].span.line, 3);
    assert_eq!(meta.headings[2].span.line, 6);
}

#[test]
fn block_ids() {
    let src = "para ^p1\n\n- item ^i-2\n\n> quote\n^q3\n\n^alone\n\nmid ^no more\n\n`code ^no`\n\nunder ^under_score\n";
    let meta = parse_note(src);
    let ids: Vec<_> = meta.block_ids.iter().map(|b| b.id.as_str()).collect();
    assert_eq!(ids, ["p1", "i-2", "q3", "alone"]);
    for b in &meta.block_ids {
        assert_eq!(slice(src, &b.span), format!("^{}", b.id));
    }
}

#[test]
fn callouts() {
    let src = "> [!Note]\n> body\n\n> [!tip]+ Open title\n> x\n\n> [!bug]- \n> y\n\n> [!a|meta] T\n> z\n\n> plain\n";
    let meta = parse_note(src);
    let got: Vec<_> = meta
        .callouts
        .iter()
        .map(|c| {
            (
                c.kind.as_str(),
                c.fold,
                c.title.as_deref(),
                c.metadata.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            ("note", None, None, None),
            ("tip", Some(Fold::Expanded), Some("Open title"), None),
            ("bug", Some(Fold::Collapsed), None, None),
            ("a", None, Some("T"), Some("meta")),
        ]
    );
    assert_eq!(slice(src, &meta.callouts[0].span), "> [!Note]\n> body");
}

#[test]
fn nested_callouts_list_outer_first() {
    let meta = parse_note("> [!a] A\n> > [!b] B\n> > text\n");
    let kinds: Vec<_> = meta.callouts.iter().map(|c| c.kind.as_str()).collect();
    assert_eq!(kinds, ["a", "b"]);
}

#[test]
fn tasks_with_any_status() {
    let src = "- [ ] open\n- [x] done\n- [X] done too\n- [/] part\n- [-] no\n- [!] hot\n";
    let meta = parse_note(src);
    let got: Vec<_> = meta.tasks.iter().map(|t| (t.status, t.checked)).collect();
    assert_eq!(
        got,
        [
            (' ', false),
            ('x', true),
            ('X', true),
            ('/', true),
            ('-', true),
            ('!', true)
        ]
    );
}

#[test]
fn task_text_is_the_first_line_untouched() {
    let src = "- [ ] Pay 📅 2026-12-05 🔁 every week #money [[Bank]]  \n  continued\n";
    let meta = parse_note(src);
    assert_eq!(
        meta.tasks[0].text,
        "Pay 📅 2026-12-05 🔁 every week #money [[Bank]]"
    );
    assert_eq!(
        slice(src, &meta.tasks[0].span),
        "- [ ] Pay 📅 2026-12-05 🔁 every week #money [[Bank]]"
    );
    assert_eq!(meta.tags[0].name, "money");
}

#[test]
fn task_depth_counts_enclosing_list_items() {
    let meta = parse_note("- [ ] a\n  - [ ] b\n    - plain\n      - [ ] c\n");
    let depths: Vec<_> = meta.tasks.iter().map(|t| t.depth).collect();
    assert_eq!(depths, [0, 1, 3]);
}

#[test]
fn things_that_are_not_tasks() {
    let src = "- []no\n- [xx] two\n- [ ]glued\n[ ] bare\n\n```\n- [ ] code\n```\n\n    - [ ] indented code\n\n`- [ ] span`\n";
    assert_eq!(parse_note(src).tasks, []);
}

// ---- positions and whole-note behaviour -------------------------------------------------

#[test]
fn spans_are_byte_offsets_after_multibyte_text() {
    let src = "日本語 #タグ and [[ノート]]\n";
    let meta = parse_note(src);
    assert_eq!(slice(src, &meta.tags[0].span), "#タグ");
    assert_eq!(slice(src, &meta.links[0].span), "[[ノート]]");
}

#[test]
fn crlf_line_endings() {
    let src = "---\r\ntags: [a]\r\n---\r\n# H\r\n\r\n- [ ] t #x\r\n";
    let meta = parse_note(src);
    assert_eq!(meta.frontmatter_tags, ["a"]);
    assert_eq!(meta.headings[0].text, "H");
    assert_eq!(meta.headings[0].span.line, 4);
    assert_eq!(meta.tasks[0].text, "t #x");
    assert_eq!(meta.tasks[0].span.line, 6);
    assert_eq!(slice(src, &meta.tags[0].span), "#x");
}

#[test]
fn byte_order_mark_is_skipped_and_offsets_stay_true() {
    let src = "\u{feff}---\ntags: [a]\n---\n#x [[y]]\n";
    let meta = parse_note(src);
    assert_eq!(meta.frontmatter_tags, ["a"]);
    assert_eq!(
        slice(src, &meta.frontmatter.expect("frontmatter").span),
        "---\ntags: [a]\n---"
    );
    assert_eq!(slice(src, &meta.tags[0].span), "#x");
    assert_eq!(slice(src, &meta.links[0].span), "[[y]]");
}

#[test]
fn empty_and_blank_notes() {
    assert_eq!(parse_note(""), NoteMetadata::default());
    assert_eq!(parse_note("\n\n  \n"), NoteMetadata::default());
}

#[test]
fn metadata_survives_a_json_round_trip() {
    let src = "---\ntitle: T\nn: 1\nf: 1.0\nl: [a, 2]\nm: {k: [true, null]}\naliases: [x]\nu: \"[[L]]\"\n---\n\
               # H ^h\n\n#tag [[a#b|c]] ![[e.png|9]] [m](m.md)\n\n> [!note]+ T\n> - [/] task\n";
    let meta = parse_note(src);
    let json = serde_json::to_string(&meta).expect("serialize");
    let back: NoteMetadata = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(meta, back);
}

#[test]
fn properties_serialize_as_plain_json() {
    let meta = parse_note("---\na: 1\nb: [x, 2.5]\nc: {d: null}\n---\n");
    let props = meta.frontmatter.expect("frontmatter").properties;
    let json = serde_json::to_string(&props).expect("serialize");
    assert_eq!(json, r#"{"a":1,"b":["x",2.5],"c":{"d":null}}"#);
}

#[test]
fn hostile_input_does_not_panic() {
    let deep_quotes = ">".repeat(2000) + " x";
    let deep_lists = (0..300).fold(String::new(), |mut s, i| {
        s.push_str(&"  ".repeat(i % 40));
        s.push_str("- [ ] t\n");
        s
    });
    let cases = [
        "[[".repeat(500),
        "[[a]]".repeat(500),
        "#".repeat(1000),
        "`".repeat(1001),
        "---\n".repeat(50),
        "![[".to_string(),
        "\u{0}\u{1}\u{7f}".to_string(),
        deep_quotes,
        deep_lists,
        "%%".repeat(300),
        "$".repeat(301),
    ];
    for src in &cases {
        let meta = parse_note(src);
        for t in &meta.tags {
            assert!(src.get(t.span.start..t.span.end).is_some());
        }
    }
}

// ---- UTF-16 conversion ---------------------------------------------------------------

/// The text a UTF-16 span covers, read the way JavaScript reads a string.
fn slice16(src: &str, span: &Span) -> String {
    let units: Vec<u16> = src.encode_utf16().collect();
    String::from_utf16(&units[span.start..span.end]).expect("span on character boundaries")
}

#[test]
fn utf16_spans_count_code_units_not_bytes() {
    // 2-byte (é), 3-byte (€), and 4-byte (a surrogate pair in UTF-16) characters before
    // every kind of span.
    let src = "---\ntitle: Café\n---\n# Größe €\n\n😀 #tag [[Näme|ali]] ![[img.png]]\n- [x] ünï 😀\n> [!note] ✓\n> body ^blk\n";
    let bytes = parse_note(src);
    let mut meta = bytes.clone();
    meta.to_utf16(src);

    assert_ne!(bytes.tags[0].span.start, meta.tags[0].span.start);
    assert_eq!(slice16(src, &meta.tags[0].span), "#tag");
    assert_eq!(slice16(src, &meta.links[0].span), "[[Näme|ali]]");
    assert_eq!(slice16(src, &meta.embeds[0].span), "![[img.png]]");
    assert_eq!(slice16(src, &meta.headings[0].span), "# Größe €");
    assert!(slice16(src, &meta.tasks[0].span).starts_with("- [x] ünï 😀"));
    assert!(slice16(src, &meta.callouts[0].span).starts_with("> [!note] ✓"));
    assert_eq!(slice16(src, &meta.block_ids[0].span), "^blk");
    let fm = meta.frontmatter.as_ref().expect("frontmatter");
    assert_eq!(slice16(src, &fm.span), "---\ntitle: Café\n---");
    // Lines do not change.
    assert_eq!(bytes.tags[0].span.line, meta.tags[0].span.line);
}

#[test]
fn utf16_conversion_leaves_ascii_and_a_bom_alone() {
    let src = "# Hi #a\n";
    let mut meta = parse_note(src);
    let before = meta.clone();
    meta.to_utf16(src);
    assert_eq!(meta, before);

    // The BOM is one UTF-16 unit and three bytes.
    let src = "\u{feff}# Hi #a\n";
    let mut meta = parse_note(src);
    meta.to_utf16(src);
    assert_eq!(slice16(src, &meta.tags[0].span), "#a");
}
