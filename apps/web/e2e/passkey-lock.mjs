// Proves P1-18's "Done when" in Chromium: a vault created with a passkey opens only after the
// passkey or the recovery phrase, and both unwrap the same vault key. The passkey is a CDP
// virtual authenticator (ctap2, internal, resident keys, user verification, PRF).
// Also: "Lock vault" from the palette leaves nothing of the vault in the page and no switcher;
// a wrong or misspelt phrase, a failed user verification and a missing credential keep the vault
// locked; a second protected vault has another key.
// The key is compared through the `?e2e` hook `__robsidianLockFingerprint()` (a truncated hash).
// The first lock screen of a page load asks for the passkey by itself (no click). So wherever a
// check needs the screen to stay locked after a reload, the authenticator's user verification is
// made to fail first: the automatic attempt then fails silently (no message, buttons enabled).
// Usage: pnpm build && node e2e/passkey-lock.mjs
// Starts a vite preview itself unless BASE_URL (or E2E_URL) is set, for example to the deployed
// site. Passkey protection is offered on localhost and the production host only.
import { createRequire } from "node:module";
import assert from "node:assert/strict";
import { row, rowPaths } from "./tree-helpers.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const PORT = 4460; // not one of the other e2e scripts' ports: other worktrees run them too
// `localhost`, not 127.0.0.1: WebAuthn refuses an IP address as the relying party id.
const base = process.env.BASE_URL ?? process.env.E2E_URL ?? `http://localhost:${PORT}/`;
const url = new URL(base);
url.searchParams.set("e2e", "");

let server;
if (!process.env.BASE_URL && !process.env.E2E_URL) {
  const { preview } = await import("vite");
  server = await preview({ preview: { port: PORT, strictPort: true, host: "127.0.0.1" } });
}

const browser = await chromium.launch();
try {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, colorScheme: "light" });
  const page = await ctx.newPage();
  page.setDefaultTimeout(20_000);
  // Counts `credentials.get()` calls of this page load and, while the tab's sessionStorage flag is
  // set, rejects them like a dismissed prompt (NotAllowedError). Chromium's virtual authenticator
  // cannot be made to fail and then work again (user verification stays refused once switched
  // off), and this works the same against a deployed site.
  await page.addInitScript(() => {
    const creds = navigator.credentials;
    const real = creds.get.bind(creds);
    window.__getCalls = 0;
    creds.get = (options) => {
      window.__getCalls++;
      if (sessionStorage.getItem("e2e.failGets") === "1") return Promise.reject(new DOMException("dismissed", "NotAllowedError"));
      return real(options);
    };
  });
  const problems = [];
  page.on("pageerror", (e) => problems.push(`pageerror: ${e.message}`));
  page.on("console", (m) => m.type() === "error" && problems.push(`console: ${m.text()}`));

  // The virtual authenticator belongs to this page's target and stays across reloads.
  const cdp = await ctx.newCDPSession(page);
  await cdp.send("WebAuthn.enable", { enableUI: false });
  const addAuthenticator = async () =>
    (
      await cdp.send("WebAuthn.addVirtualAuthenticator", {
        options: { protocol: "ctap2", transport: "internal", hasResidentKey: true, hasUserVerification: true, isUserVerified: true, hasPrf: true },
      })
    ).authenticatorId;
  let authenticatorId = await addAuthenticator();

  const left = page.locator('aside[aria-label="Left sidebar"]');
  const tree = page.getByRole("tree", { name: "Files" });
  const lockScreen = page.getByTestId("lock-screen");
  const lockError = page.getByTestId("lock-error");
  const fingerprint = () => page.evaluate(() => window.__robsidianLockFingerprint());
  const bodyText = () => page.evaluate(() => document.body.innerText);
  const NOTE = "Quokka plan";
  const SECRET = "the quokka password is mango";

  /** Picker → create a protected vault → passkey → phrase → three-word check. Returns the words. */
  async function createProtected(name) {
    await page.getByTestId("vault-picker").waitFor();
    await page.locator("#vault-name").fill(name);
    const protect = page.getByRole("checkbox", { name: /Protect with a passkey/ });
    assert.equal(await protect.count(), 1, `"Protect with a passkey" is offered on ${url.hostname}`);
    assert.equal(await protect.isChecked(), true, "a new vault is protected with a passkey by default");
    await protect.check();
    await page.getByRole("button", { name: "Create vault" }).click();
    await page.getByTestId("protect-vault").waitFor();
    assert.match(await page.getByTestId("not-encrypted").textContent(), /not encryption/);
    await page.getByRole("button", { name: "Create passkey" }).click();
    const list = page.getByTestId("recovery-phrase");
    await list.waitFor();
    const words = await list.locator(".recovery-word").allTextContents();
    assert.equal(words.length, 24, "the phrase has 24 words");
    assert.equal(await page.getByRole("button", { name: "Continue", exact: true }).isDisabled(), true, "Continue waits for “I saved it”");
    await page.getByRole("checkbox", { name: "I saved it" }).check();
    await page.getByRole("button", { name: "Continue", exact: true }).click();
    const inputs = page.locator(".recovery-check input");
    await inputs.first().waitFor();
    const labels = await page.locator(".recovery-check label").allTextContents();
    const positions = labels.map((l) => Number(/Word (\d+)/.exec(l)[1]) - 1);
    assert.equal(new Set(positions).size, 3, "three distinct words are asked");
    // A wrong word is refused and nothing is saved yet.
    for (let i = 0; i < 3; i++) await inputs.nth(i).fill(i === 0 ? "zzz" : words[positions[i]]);
    await page.getByRole("button", { name: "Finish" }).click();
    await lockError.waitFor();
    assert.match(await lockError.textContent(), new RegExp(`Word ${positions[0] + 1}`));
    await inputs.nth(0).fill(` ${words[positions[0]].toUpperCase()} `);
    await page.getByRole("button", { name: "Finish" }).click();
    await tree.waitFor();
    assert.equal((await page.getByTestId("switch-vault").textContent()).trim(), name);
    return words;
  }

  const failGets = (on) => page.evaluate((v) => sessionStorage.setItem("e2e.failGets", v ? "1" : "0"), on);
  const getCalls = () => page.evaluate(() => window.__getCalls);
  /** The automatic attempt failed without a word: no error, no "waiting" line, both buttons usable. */
  const assertSilent = async (why, calls) => {
    await page.waitForTimeout(1200); // the automatic attempt has long failed (or would have started)
    if (calls !== undefined) assert.equal(await getCalls(), calls, `${why}: ${calls} passkey prompt(s) were asked for`);
    assert.equal(await lockError.count(), 0, `${why}: the failed automatic attempt shows no error`);
    assert.equal(await page.getByTestId("lock-waiting").count(), 0, `${why}: nothing is waiting for a passkey`);
    assert.equal(await page.getByRole("button", { name: "Unlock with passkey" }).isEnabled(), true, `${why}: the passkey button is enabled`);
    assert.equal(await page.getByRole("button", { name: "Use recovery phrase" }).isEnabled(), true, `${why}: the phrase button is enabled`);
  };
  const assertLocked = async (why) => {
    await lockScreen.waitFor();
    assert.equal(await tree.count(), 0, `${why}: no file tree`);
    assert.equal(await page.locator(".cm-editor").count(), 0, `${why}: no editor`);
    assert.equal(await fingerprint(), null, `${why}: the fingerprint hook returns null while locked`);
    const text = await bodyText();
    assert.ok(!text.includes(NOTE) && !text.includes(SECRET), `${why}: the note's title and body are not in the page`);
  };

  // 1. A protected vault, its key fingerprint before any reload, and a note.
  await page.goto(url.href);
  const words = await createProtected("Locked vault");
  const atCreation = await fingerprint();
  assert.match(atCreation ?? "", /^[0-9a-f]{32}$/, "the hook gives the unlocked key's fingerprint");
  await tree.click({ button: "right", position: { x: 100, y: 300 } });
  await page.getByRole("menu", { name: "File actions" }).getByRole("menuitem", { name: "New note" }).click();
  const title = left.getByRole("textbox", { name: "Rename Untitled" });
  await title.fill(NOTE);
  await title.press("Enter");
  await row(page, `${NOTE}.md`).waitFor();
  await row(page, `${NOTE}.md`).click();
  await page.locator(".cm-editor[data-doc-sync='synced']").waitFor();
  await page.getByRole("textbox", { name: `Editing ${NOTE}.md` }).click();
  await page.keyboard.type(SECRET);
  await page.locator(".cm-editor[data-doc-sync='synced']").waitFor();
  await page.waitForTimeout(700); // the core's write debounce (500 ms)

  // 2. "Vault: Lock vault" from the palette, no reload: nothing of the vault stays, no switcher.
  const callsAtCreation = await getCalls(); // setup's own check of the new passkey
  await page.keyboard.press("Control+p");
  await page.getByTestId("palette").waitFor();
  await page.getByTestId("palette-input").fill("Lock vault");
  await page.locator('[data-testid="palette"] .picker-item', { hasText: "Vault: Lock vault" }).first().click();
  await assertLocked("after Lock vault");
  for (const key of ["Control+o", "Control+p"]) {
    await page.keyboard.press(key);
    await page.waitForTimeout(200);
    assert.equal(await page.getByTestId("switcher").count(), 0, `${key} opens no switcher while locked`);
    assert.equal(await page.getByTestId("palette").count(), 0, `${key} opens no palette while locked`);
  }
  assert.match(await page.getByTestId("not-encrypted").textContent(), /access gate, not encryption/);
  // The authenticator works, yet nothing asks for the passkey: the user just locked the vault.
  await assertSilent("after Lock vault (no automatic prompt)", callsAtCreation);
  await assertLocked("after Lock vault, a second later");

  // 3. Reload with user verification failing: the automatic attempt fails silently and the vault
  // stays locked. The button then unlocks the same key, and the note is there.
  await failGets(true);
  await page.reload();
  await assertLocked("after a reload");
  await assertSilent("after a reload with a dismissed prompt", 1);
  await failGets(false);
  await page.getByRole("button", { name: "Unlock with passkey" }).click();
  await tree.waitFor();
  assert.deepEqual(await rowPaths(page), [`${NOTE}.md`]);
  const byPasskey = await fingerprint();
  assert.equal(byPasskey, atCreation, "the passkey unwraps the vault key made at creation");
  await row(page, `${NOTE}.md`).click();
  await page.locator(".cm-editor[data-doc-sync='synced']").waitFor();
  assert.ok((await bodyText()).includes(SECRET), "the note's text is back after unlocking");

  // 3b. Bookmark the note, so its title sits in the browser-wide localStorage keys, then leave
  // for the sample vault while unlocked: neither the restored tab nor the bookmark shows there.
  await page.getByRole("tablist").getByRole("button", { name: `Bookmark ${NOTE}`, includeHidden: true }).click();
  await page.waitForTimeout(1000); // the shell's layout write debounce
  const stored = await page.evaluate(() => [localStorage.getItem("robsidian.shell.v1"), localStorage.getItem("robsidian.vault.bookmarks.json")]);
  assert.ok(stored[0]?.includes(NOTE), "the note's tab is in the persisted layout");
  assert.ok(stored[1]?.includes(NOTE), "the note is bookmarked");
  const sampleUrl = new URL(url.href);
  sampleUrl.searchParams.set("vault", "sample");
  await page.goto(sampleUrl.href);
  await page.getByTestId("sample-vault").waitFor();
  assert.ok(!(await bodyText()).includes(NOTE), "the sample vault does not show the locked vault's restored tab");
  for (const panel of ["Bookmarks", "Projects"]) {
    await page.getByRole("button", { name: panel, exact: true }).click();
    await page.getByTestId("panel-masked").waitFor();
    assert.ok(!(await bodyText()).includes(NOTE), `the ${panel} panel does not show the locked vault's note`);
  }
  await page.getByRole("button", { name: "Files", exact: true }).click(); // the left panel choice persists
  await page.waitForTimeout(1000);
  await failGets(true);
  await page.goto(url.href);
  await assertLocked("after coming back from the sample vault");
  await assertSilent("after coming back from the sample vault", 1);

  // 3c. Reload with a working authenticator: the passkey prompt comes up by itself and the vault
  // opens with no click, with the same key.
  await failGets(false);
  await page.reload();
  await tree.waitFor();
  assert.equal(await getCalls(), 1, "one passkey prompt, not two");
  assert.equal(await fingerprint(), atCreation, "a reload opens the vault by itself, with the key made at creation");
  assert.deepEqual(await rowPaths(page), [`${NOTE}.md`]);
  assert.equal(await lockScreen.count(), 0, "no lock screen is left after the automatic unlock");
  assert.equal(await lockError.count(), 0, "no error after the automatic unlock");

  // 4. Reload (verification failing): a valid phrase of another vault and a misspelt one are refused.
  await failGets(true);
  await page.reload();
  await assertLocked("after a second reload");
  await assertSilent("after a second reload", 1);
  await page.getByRole("button", { name: "Use recovery phrase" }).click();
  const phraseBox = page.getByLabel("Recovery phrase (24 words)");
  await phraseBox.fill(`${"abandon ".repeat(23)}art`); // BIP39's all-zero 24-word vector: valid, wrong
  await page.getByRole("button", { name: "Unlock", exact: true }).click();
  await lockError.waitFor();
  assert.match(await lockError.textContent(), /does not unlock this vault/);
  await assertLocked("after a wrong phrase");
  const misspelt = [...words];
  misspelt[5] = `${misspelt[5]}x`;
  await phraseBox.fill(misspelt.join(" "));
  await page.getByRole("button", { name: "Unlock", exact: true }).click();
  await page.waitForFunction(() => /Word 6 is not/.test(document.querySelector('[data-testid="lock-error"]')?.textContent ?? ""));
  await assertLocked("after a misspelt phrase");

  // 5. The captured phrase, in capitals and on several lines, unwraps the same key.
  await phraseBox.fill(`${words.slice(0, 12).join(" ").toUpperCase()}\n  ${words.slice(12).join("  ")}\n`);
  await page.getByRole("button", { name: "Unlock", exact: true }).click();
  await tree.waitFor();
  assert.equal(await fingerprint(), atCreation, "the recovery phrase unwraps the vault key made at creation");

  // 6. A failed user verification (as a cancelled prompt; the authenticator stays refusing, so this
  // is the last step that uses its credential) keeps the vault locked: silently when it
  // is the automatic attempt, with a message when the button is clicked.
  await failGets(false);
  await cdp.send("WebAuthn.setUserVerified", { authenticatorId, isUserVerified: false });
  await page.reload();
  await assertLocked("before a cancelled prompt");
  await assertSilent("after a cancelled automatic prompt", 1);
  await page.getByRole("button", { name: "Unlock with passkey" }).click();
  await lockError.waitFor();
  await assertLocked("after a cancelled prompt");
  assert.equal(await getCalls(), 2, "the click asked once more");

  // 7. A fresh authenticator without the vault's credential cannot unlock it.
  await cdp.send("WebAuthn.removeVirtualAuthenticator", { authenticatorId });
  authenticatorId = await addAuthenticator();
  await page.reload();
  await assertLocked("with another authenticator");
  await assertSilent("with another authenticator", 1);
  await page.getByRole("button", { name: "Unlock with passkey" }).click();
  await lockError.waitFor();
  await assertLocked("after unlocking with another authenticator");

  // 7b. Damaged lock data keeps the vault locked with no way to unlock; restored, it works again.
  const lockKey = await page.evaluate(() => Object.keys(localStorage).find((k) => k.startsWith("robsidian.lock.")));
  assert.ok(lockKey, "the lock record is in localStorage");
  const original = await page.evaluate((k) => localStorage.getItem(k), lockKey);
  await page.evaluate((k) => localStorage.setItem(k, '{"version":1,"rpId":"localhost","prfSalt":"A"}'), lockKey);
  await page.reload();
  await assertLocked("with damaged lock data");
  assert.match(await lockScreen.textContent(), /cannot be read/);
  assert.equal(await page.getByRole("button", { name: "Unlock with passkey" }).count(), 0, "no passkey button on damaged lock data");
  assert.equal(await page.getByRole("button", { name: "Use recovery phrase" }).count(), 0, "no phrase button on damaged lock data");
  await page.evaluate(([k, v]) => localStorage.setItem(k, v), [lockKey, original]);
  await page.reload();
  await lockScreen.getByRole("button", { name: "Unlock with passkey" }).waitFor();

  // 8. A second protected vault has a different key.
  await page.getByRole("button", { name: "Choose another vault" }).click();
  await page.getByTestId("vault-picker").waitFor();
  assert.match(await page.getByRole("list", { name: "Vaults" }).textContent(), /Locked vault · Locked/);
  await createProtected("Second vault");
  const second = await fingerprint();
  assert.match(second ?? "", /^[0-9a-f]{32}$/);
  assert.notEqual(second, atCreation, "another vault has another key");

  // A cancelled prompt or a missing credential is logged by Chromium as an error; nothing else.
  const unexpected = problems.filter((p) => !/NotAllowedError|The operation either timed out or was not allowed/.test(p));
  assert.deepEqual(unexpected, [], "no page errors");
  console.log(`PASS passkey-lock on ${url.origin}: passkey and phrase unwrap the key made at creation; a reload opens the vault with no click; Lock vault, wrong phrases, failed verification and another authenticator keep it locked, silently when the automatic prompt fails`);
} catch (e) {
  try { await browser.contexts()[0]?.pages()[0]?.screenshot({ path: process.env.E2E_FAIL_SHOT ?? "e2e/__failures__/passkey-lock.png" }); } catch {}
  console.error(`FAIL passkey-lock: ${e instanceof Error ? e.stack : e}`);
  process.exitCode = 1;
} finally {
  await browser.close();
  await server?.close();
}
