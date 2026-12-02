import { describe, expect, it } from "vitest";
import { closeBrackets, insertBracket } from "@codemirror/autocomplete";
import { EditorState } from "@codemirror/state";
import {
  indentListLess,
  indentListMore,
  insertLink,
  toggleBold,
  toggleComment,
  toggleItalic,
  toggleStrikethrough,
  toggleTask,
} from "./commands.ts";
import { continueMarkup } from "./keymap.ts";
import { deleteMarkupBackward } from "@codemirror/lang-markdown";
import { run, show, stateFrom } from "./testing.ts";


describe("bold and italic", () => {
  it("wraps a selection and keeps it selected", () => {
    expect(run(toggleBold, "a «word» b")).toBe("a **«word»** b");
    expect(run(toggleItalic, "a «word» b")).toBe("a *«word»* b");
  });
  it("unwraps when the markers are just outside the selection", () => {
    expect(run(toggleBold, "a **«word»** b")).toBe("a «word» b");
    expect(run(toggleItalic, "a *«word»* b")).toBe("a «word» b");
  });
  it("unwraps when the selection includes the markers", () => {
    expect(run(toggleBold, "a «**word**» b")).toBe("a «word» b");
    expect(run(toggleItalic, "a «*word*» b")).toBe("a «word» b");
  });
  it("tells italic from bold, which share the asterisk", () => {
    expect(run(toggleItalic, "**«word»**")).toBe("***«word»***");
    expect(run(toggleBold, "*«word»*")).toBe("***«word»***");
    expect(run(toggleItalic, "***«word»***")).toBe("**«word»**");
    expect(run(toggleBold, "***«word»***")).toBe("*«word»*");
  });
  it("inserts a pair at a bare cursor and removes an empty pair", () => {
    expect(run(toggleBold, "a ¦ b")).toBe("a ****¦ b".replace("****¦", "**¦**"));
    expect(run(toggleItalic, "a ¦ b")).toBe("a *¦* b");
    expect(run(toggleBold, "a **¦** b")).toBe("a ¦ b");
  });
  it("steps out of the markers on the second press, so Mod-b word Mod-b types **word**", () => {
    expect(run(toggleBold, "**bold¦**")).toBe("**bold**¦");
    expect(run(toggleItalic, "*it¦*")).toBe("*it*¦");
    expect(run(toggleStrikethrough, "~~x¦~~")).toBe("~~x~~¦");
    // Not inside a marked run: a new pair opens.
    expect(run(toggleBold, "a¦ **b**")).toBe("a**¦** **b**");
  });
  it("does not treat two separate bold words as one run", () => {
    const out = run(toggleBold, "«**a** and **b**»");
    expect(out).toBe("**«**a** and **b**»**");
  });
  it("keeps whitespace at the selection edge outside the markers", () => {
    expect(run(toggleBold, "a« word »b")).toBe("a **«word»** b");
  });
  it("works on every selection", () => {
    expect(run(toggleBold, "«a» «b»")).toBe("**«a»** **«b»**");
  });
  it("toggles strikethrough", () => {
    expect(run(toggleStrikethrough, "«x»")).toBe("~~«x»~~");
    expect(run(toggleStrikethrough, "~~«x»~~")).toBe("«x»");
  });
});

describe("links", () => {
  it("puts the cursor in the parentheses after wrapping a selection", () => {
    expect(run(insertLink, "see «this»")).toBe("see [this](¦)");
  });
  it("puts the cursor in the brackets with nothing selected", () => {
    expect(run(insertLink, "see ¦")).toBe("see [¦]()");
  });
  it("uses a selected URL as the target", () => {
    expect(run(insertLink, "«https://example.com/a»")).toBe("[¦](https://example.com/a)");
  });
});

describe("task checkbox", () => {
  it("swaps open and done", () => {
    expect(run(toggleTask, "- [ ] buy¦")).toBe("- [x] buy¦");
    expect(run(toggleTask, "- [x] buy¦")).toBe("- [ ] buy¦");
    expect(run(toggleTask, "1. [X] buy¦")).toBe("1. [ ] buy¦");
  });
  it("adds a checkbox to a list item and to a plain line", () => {
    expect(run(toggleTask, "- buy¦")).toBe("- [ ] buy¦");
    expect(run(toggleTask, "text¦")).toBe("- [ ] text¦");
    expect(run(toggleTask, "  * nested¦")).toBe("  * [ ] nested¦");
  });
  it("puts a cursor on an empty line after the new checkbox", () => {
    expect(run(toggleTask, "¦")).toBe("- [ ] ¦");
  });
  it("toggles each selected line on its own", () => {
    expect(run(toggleTask, "«- [ ] a\n- [x] b\nc»")).toBe("«- [x] a\n- [ ] b\n- [ ] c»");
  });
  it("leaves code alone", () => {
    const code = "```\n- [ ] x¦\n```";
    expect(run(toggleTask, code)).toBe(code);
  });
});

describe("list indent", () => {
  it("indents list items one level with Tab and back with Shift-Tab", () => {
    expect(run(indentListMore, "- a\n- b¦")).toBe("- a\n\t- b¦");
    expect(run(indentListLess, "- a\n\t- b¦")).toBe("- a\n- b¦");
  });
  it("indents every selected item", () => {
    expect(run(indentListMore, "- a\n«- b\n- c»")).toBe("- a\n\t«- b\n\t- c»");
  });
  it("indents from anywhere on the line, not only at its start", () => {
    expect(run(indentListMore, "1. ab¦c")).toBe("\t1. ab¦c");
  });
  it("takes spaces off too", () => {
    expect(run(indentListLess, "    - a¦")).toBe("   - a¦");
  });
  it("inserts a tab on a line that is not a list item", () => {
    expect(run(indentListMore, "text¦")).toBe("text\t¦");
  });
  it("does nothing, and still handles the key, when there is no indent to remove", () => {
    expect(run(indentListLess, "- a¦")).toBe("- a¦");
  });
});

describe("Enter in lists", () => {
  const press = (marked: string) => run(continueMarkup, marked);
  it("continues bullets, numbers and tasks", () => {
    expect(press("- one¦")).toBe("- one\n- ¦");
    expect(press("1. one¦")).toBe("1. one\n2. ¦");
    expect(press("- [x] done¦")).toBe("- [x] done\n- [ ] ¦");
    expect(press("- [ ] todo¦")).toBe("- [ ] todo\n- [ ] ¦");
  });
  it("keeps the nesting", () => {
    expect(press("- a\n\t- b¦")).toBe("- a\n\t- b\n\t- ¦");
  });
  it("ends the list on an empty item", () => {
    expect(press("- one\n- ¦")).toBe("- one\n¦");
  });
  it("continues a quote", () => {
    expect(press("> hi¦")).toBe("> hi\n> ¦");
  });
  it("Backspace removes the marker of an empty item", () => {
    expect(run(deleteMarkupBackward, "- ¦")).toBe("¦");
  });
});

describe("comments", () => {
  it("wraps and unwraps a selection", () => {
    expect(run(toggleComment, "a «hidden» b")).toBe("a %% «hidden» %% b");
    expect(run(toggleComment, "a «%% hidden %%» b")).toBe("a «hidden» b");
    expect(run(toggleComment, "a %% «hidden» %% b")).toBe("a «hidden» b");
    expect(run(toggleComment, "a %%«hidden»%% b")).toBe("a «hidden» b");
  });
  it("toggles the whole line when nothing is selected", () => {
    expect(run(toggleComment, "  some te¦xt  ")).toBe("  %% some te¦xt %%  ");
    expect(run(toggleComment, "%% some te¦xt %%")).toBe("some te¦xt");
  });
  it("opens an empty comment on an empty line", () => {
    expect(run(toggleComment, "¦")).toBe("%% ¦ %%");
  });
});

describe("brackets", () => {
  it("closes [[ ]] and types over the closing pair", () => {
    let state = EditorState.create({ doc: "", extensions: [closeBrackets()] });
    const type = (ch: string) => {
      const tr = insertBracket(state, ch);
      state = tr ? tr.state : state.update(state.replaceSelection(ch)).state;
    };
    type("[");
    type("[");
    expect(show(state)).toBe("[[¦]]");
    type("]");
    type("]");
    expect(show(state)).toBe("[[]]¦");
  });
});

describe("test helper", () => {
  it("round-trips markers", () => {
    expect(show(stateFrom("a«b»c¦d"))).toBe("a«b»c¦d");
  });
});
