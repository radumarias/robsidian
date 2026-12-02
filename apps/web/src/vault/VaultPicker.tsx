import { useState, type FormEvent } from "react";
import type { VaultSummary } from "../core/protocol.gen.ts";
import { useCoreStatus } from "../core/useCore.ts";
import { passkeysOffered } from "../lock/index.ts";
import { useVaultSession, vaultSession } from "./instance.ts";

const when = (ms: number | null) => (ms === null ? "never opened" : `opened ${new Date(ms).toLocaleString()}`);

/**
 * The first screen when no vault is open: the vaults in this browser, a form to create one,
 * and the states in between (opening, open in another tab, failed).
 */
export function VaultPicker() {
  const phase = useVaultSession((s) => s.phase);
  const vaults = useVaultSession((s) => s.vaults);
  const notice = useVaultSession((s) => s.notice);
  const lockedIds = useVaultSession((s) => s.lockedIds);
  const core = useCoreStatus();
  const [name, setName] = useState("My vault");
  const [confirming, setConfirming] = useState<VaultSummary | null>(null);
  const [busy, setBusy] = useState(false);
  const offerPasskey = passkeysOffered();
  // On the hosts that offer passkeys, new vaults are protected unless the user opts out.
  const [protect, setProtect] = useState(offerPasskey);

  const run = async (fn: () => Promise<void>) => {
    setBusy(true);
    try {
      await fn();
    } finally {
      setBusy(false);
    }
  };

  const create = (e: FormEvent) => {
    e.preventDefault();
    if (name.trim()) void run(() => vaultSession.create(name.trim(), { protect: offerPasskey && protect }));
  };

  let body;
  if (core.state === "failed" || core.state === "reloadRequired") {
    body = (
      <p role="alert" className="vault-problem">
        {core.state === "failed" ? `The core did not start: ${core.message}` : "This page is older than the app. Reload it."}
      </p>
    );
  } else if (phase.phase === "opening") {
    body = (
      <p role="status" data-testid="vault-opening">
        Opening the vault…
      </p>
    );
  } else if (phase.phase === "elsewhere") {
    body = (
      <section data-testid="vault-elsewhere" className="vault-state">
        <h2>Open in another tab</h2>
        <p>
          “{phase.name}” is open in another tab of this browser. For now a vault opens in one tab at a time: close it there, then try
          again.
        </p>
        <div className="vault-actions">
          <button type="button" className="btn" onClick={() => void run(() => vaultSession.open(phase.vaultId))} disabled={busy}>
            Try again
          </button>
          <button type="button" className="btn" onClick={() => vaultSession.pick()}>
            Choose another vault
          </button>
        </div>
      </section>
    );
  } else if (phase.phase === "failed") {
    body = (
      <section data-testid="vault-failed" className="vault-state">
        <h2>{phase.storageUnsupported ? "Vaults cannot be stored in this browser" : "The vault did not open"}</h2>
        <p role="alert">{phase.message}</p>
        <div className="vault-actions">
          <button type="button" className="btn" onClick={() => vaultSession.pick()}>
            Back to vaults
          </button>
          {phase.storageUnsupported && (
            // An explicit choice, never a silent fallback: the sample vault keeps nothing.
            <a className="btn" href="?vault=sample">
              Look around the sample vault (nothing is saved)
            </a>
          )}
        </div>
      </section>
    );
  } else {
    body = (
      <>
        {vaults.length > 0 && (
          <ul className="vault-list" aria-label="Vaults">
            {vaults.map((v) => (
              <li key={v.vaultId} className="vault-row">
                <button type="button" className="vault-open" onClick={() => void run(() => vaultSession.open(v.vaultId))} disabled={busy}>
                  <span className="vault-name">
                    {v.name}
                    {lockedIds.includes(v.vaultId) && <span className="vault-locked"> · Locked</span>}
                  </span>
                  <span className="vault-when">{when(v.lastOpenedAt)}</span>
                </button>
                <button type="button" className="btn btn-danger" aria-label={`Delete ${v.name}`} onClick={() => setConfirming(v)} disabled={busy}>
                  Delete
                </button>
              </li>
            ))}
          </ul>
        )}
        <form className="vault-create" onSubmit={create}>
          <label htmlFor="vault-name">{vaults.length ? "New vault" : "Create your first vault"}</label>
          <div className="vault-create-row">
            <input id="vault-name" value={name} onChange={(e) => setName(e.target.value)} maxLength={120} />
            <button type="submit" className="btn" disabled={busy || !name.trim()}>
              Create vault
            </button>
          </div>
          {offerPasskey ? (
            <label className="vault-check">
              <input type="checkbox" checked={protect} onChange={(e) => setProtect(e.target.checked)} /> Protect with a passkey
              <span className="vault-hint"> (asks for a passkey or a recovery phrase before the vault opens; notes are not encrypted yet)</span>
            </label>
          ) : (
            <p className="vault-hint" data-testid="passkey-not-offered">
              Passkey protection is offered on the main site only: a passkey works only on the web address it was made on.
            </p>
          )}
          <p className="vault-hint">Notes are kept in this browser&apos;s private storage. Export to move them elsewhere.</p>
        </form>
      </>
    );
  }

  return (
    <div className="vault-picker" data-testid="vault-picker">
      <main className="vault-card" aria-labelledby="vault-title">
        <h1 id="vault-title">Robsidian</h1>
        {notice && (
          <p role="alert" className="vault-problem">
            {notice}
          </p>
        )}
        {body}
      </main>
      {confirming && (
        <div className="tree-dialog-backdrop" onClick={() => setConfirming(null)} onKeyDown={(e) => e.key === "Escape" && setConfirming(null)}>
          <div className="tree-dialog" role="alertdialog" aria-modal="true" aria-labelledby="vault-delete-title" onClick={(e) => e.stopPropagation()}>
            <h2 id="vault-delete-title">Delete “{confirming.name}”?</h2>
            <p>Its notes are removed from this browser for good. This cannot be undone.</p>
            <div className="tree-dialog-actions">
              <button type="button" className="btn" onClick={() => setConfirming(null)} autoFocus>
                Cancel
              </button>
              <button
                type="button"
                className="btn btn-danger"
                onClick={() => {
                  const v = confirming;
                  setConfirming(null);
                  void run(() => vaultSession.remove(v.vaultId));
                }}
              >
                Delete vault
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
