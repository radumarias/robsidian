// Shared helpers for e2e tests that drive the file tree panel.

/** The tree row for a vault path. */
export const row = (page, path) => page.locator(`aside[aria-label="Left sidebar"] [role="treeitem"][data-path="${path}"]`);

/** Open every folder above `path` so its row is on screen. */
export async function revealRow(page, path) {
  const parts = path.split("/").slice(0, -1);
  for (let i = 1; i <= parts.length; i++) {
    const folder = row(page, parts.slice(0, i).join("/"));
    if ((await folder.getAttribute("aria-expanded")) === "false") await folder.click();
  }
  return row(page, path);
}

/** Click a note in the tree (opening its folders first). */
export async function openFromTree(page, path) {
  await (await revealRow(page, path)).click();
}

/** The `data-path` of every row on screen, top to bottom. */
export const rowPaths = (page) =>
  page.locator('aside[aria-label="Left sidebar"] [role="treeitem"]').evaluateAll((els) => els.map((e) => e.dataset.path));
